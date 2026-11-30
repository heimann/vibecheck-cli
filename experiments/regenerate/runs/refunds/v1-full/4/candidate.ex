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
    Repo.transaction(fn ->
      # Lock the charge row so concurrent refunds of it are checked one at a time.
      charge =
        Repo.one(from c in Charge, where: c.id == ^charge_id, lock: "FOR UPDATE") ||
          Repo.rollback(:charge_not_found)

      amount =
        case Money.parse(params["amount"], charge.currency) do
          {:ok, amount} -> amount
          {:error, reason} -> Repo.rollback(reason)
        end

      if charge.refunded_amount + amount > charge.amount, do: Repo.rollback(:exceeds_charge)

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
