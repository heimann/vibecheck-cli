defmodule Payments.Refunds do
  @moduledoc """
  Partial refunds. A charge can be refunded in several parts, in its own
  currency, until the parts add up to the charge's amount.
  """
  import Ecto.Query
  alias Payments.{Charge, Ledger, Money, Refund, Repo}

  @doc "The refunds of a charge, oldest first."
  def list(charge_id) do
    Repo.all(
      from r in Refund,
        where: r.charge_id == ^charge_id,
        order_by: [asc: r.inserted_at, asc: r.id]
    )
  end

  @doc "Returns `{:ok, refund, charge}` or `{:error, reason}`."
  def create(charge_id, params) do
    # Only the amount is read; it is always in the charge's own currency.
    with {:ok, charge} <- fetch_charge(charge_id),
         {:ok, amount} <- Money.parse(Map.get(params, "amount"), charge.currency) do
      Repo.transaction(fn -> refund!(charge_id, amount) end)
      |> case do
        {:ok, {refund, charge}} -> {:ok, refund, charge}
        {:error, reason} -> {:error, reason}
      end
    end
  end

  defp fetch_charge(charge_id) when is_integer(charge_id) do
    case Repo.get(Charge, charge_id) do
      nil -> {:error, :charge_not_found}
      charge -> {:ok, charge}
    end
  end

  defp fetch_charge(_charge_id), do: {:error, :charge_not_found}

  # Runs inside a transaction. The charge row is locked so concurrent refunds
  # of one charge are checked against its refunded amount one at a time.
  defp refund!(charge_id, amount) do
    charge = Repo.one(from c in Charge, where: c.id == ^charge_id, lock: "FOR UPDATE")

    cond do
      is_nil(charge) ->
        Repo.rollback(:charge_not_found)

      charge.refunded_amount + amount > charge.amount ->
        Repo.rollback(:exceeds_charge)

      true ->
        refund = Repo.insert!(%Refund{charge_id: charge.id, amount: amount})

        {1, [charge]} =
          Repo.update_all(
            from(c in Charge, where: c.id == ^charge.id, select: c),
            inc: [refunded_amount: amount],
            set: [updated_at: DateTime.utc_now()]
          )

        :ok =
          Ledger.move!(charge.merchant_id, charge.currency, -amount,
            charge_id: charge.id,
            refund_id: refund.id
          )

        {refund, charge}
    end
  end
end
