defmodule Payments.Refunds do
  @moduledoc """
  Partial refunds. A charge can be refunded in several parts, in its own
  currency, until the parts add up to the charge's amount.
  """
  import Ecto.Query
  alias Payments.{Charge, Ledger, Money, Refund, Repo}

  def list(charge_id) do
    Repo.all(
      from r in Refund,
        where: r.charge_id == ^charge_id,
        order_by: [asc: r.inserted_at, asc: r.id]
    )
  end

  @doc "Returns `{:ok, refund, charge}` or `{:error, reason}`."
  def create(charge_id, params) do
    result =
      Repo.transaction(fn ->
        # Lock the charge row so concurrent refunds of it run one at a time and
        # each sees the refunded amount the previous one committed.
        charge =
          Repo.one(from c in Charge, where: c.id == ^charge_id, lock: "FOR UPDATE")

        with %Charge{} <- charge || {:error, :charge_not_found},
             {:ok, amount} <- Money.parse(params["amount"], charge.currency),
             :ok <- check_limit(charge, amount) do
          refund(charge, amount)
        else
          {:error, reason} -> Repo.rollback(reason)
        end
      end)

    case result do
      {:ok, {refund, charge}} -> {:ok, refund, charge}
      {:error, reason} -> {:error, reason}
    end
  end

  defp check_limit(%Charge{amount: total, refunded_amount: refunded}, amount) do
    if refunded + amount <= total, do: :ok, else: {:error, :exceeds_charge}
  end

  defp refund(charge, amount) do
    now = DateTime.utc_now()

    refund =
      Repo.insert!(%Refund{
        charge_id: charge.id,
        amount: amount,
        inserted_at: now,
        updated_at: now
      })

    {1, [charge]} =
      Repo.update_all(
        from(c in Charge, where: c.id == ^charge.id, select: c),
        inc: [refunded_amount: amount],
        set: [updated_at: now]
      )

    :ok =
      Ledger.move!(charge.merchant_id, charge.currency, -amount,
        charge_id: charge.id,
        refund_id: refund.id
      )

    {refund, charge}
  end
end
