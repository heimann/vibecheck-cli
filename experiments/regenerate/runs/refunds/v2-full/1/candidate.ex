defmodule Payments.Refunds do
  @moduledoc """
  Partial refunds. A charge can be refunded in several parts, in its own
  currency, until the parts add up to the charge's amount.
  """
  import Ecto.Query
  alias Payments.{Charge, Ledger, Money, Refund, Repo}

  @doc "The refunds of a charge, oldest first."
  def list(charge_id) do
    Repo.all(from r in Refund, where: r.charge_id == ^charge_id, order_by: [asc: r.id])
  end

  @doc "Returns `{:ok, refund, charge}` or `{:error, reason}`."
  def create(charge_id, params) do
    with %Charge{} = charge <- Repo.get(Charge, charge_id) || {:error, :charge_not_found},
         {:ok, amount} <- Money.parse(Map.get(params, "amount"), charge.currency) do
      insert(charge.id, amount)
    end
  end

  defp insert(charge_id, amount) do
    Repo.transaction(fn ->
      # Lock the charge row so concurrent refunds of it check the limit one at a time.
      charge = Repo.one!(from c in Charge, where: c.id == ^charge_id, lock: "FOR UPDATE")

      if charge.refunded_amount + amount > charge.amount do
        Repo.rollback(:exceeds_charge)
      end

      now = DateTime.utc_now()
      refund = Repo.insert!(%Refund{charge_id: charge.id, amount: amount})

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
    end)
    |> case do
      {:ok, {refund, charge}} -> {:ok, refund, charge}
      {:error, reason} -> {:error, reason}
    end
  end
end
