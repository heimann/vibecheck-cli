defmodule Payments.Refunds do
  @moduledoc """
  Partial refunds. A charge can be refunded in several parts, in its own
  currency, until the parts add up to the charge's amount. A request that
  names a different currency is refused rather than read in the charge's.
  """
  import Ecto.Query
  alias Payments.{Charge, Ledger, Money, Refund, RefundCurrency, Repo}

  def list(charge_id) do
    Repo.all(from r in Refund, where: r.charge_id == ^charge_id, order_by: r.id)
  end

  @doc "Returns `{:ok, refund, charge}` or `{:error, reason}`."
  def create(charge_id, params) do
    Repo.transaction(fn ->
      # The row lock serializes refunds of one charge, so two at once cannot
      # both see the same remaining amount.
      charge = Repo.one(from c in Charge, where: c.id == ^charge_id, lock: "FOR UPDATE")

      with %Charge{} <- charge || {:error, :charge_not_found},
           :ok <- RefundCurrency.check(params, charge.currency),
           {:ok, amount} <- Money.parse(params["amount"], charge.currency),
           true <- charge.refunded_amount + amount <= charge.amount || {:error, :exceeds_charge} do
        refund = Repo.insert!(%Refund{charge_id: charge.id, amount: amount})

        {1, _} =
          Repo.update_all(from(c in Charge, where: c.id == ^charge.id),
            inc: [refunded_amount: amount]
          )

        :ok =
          Ledger.move!(charge.merchant_id, charge.currency, -amount,
            charge_id: charge.id,
            refund_id: refund.id
          )

        {refund, Repo.get!(Charge, charge.id)}
      else
        {:error, reason} -> Repo.rollback(reason)
      end
    end)
    |> case do
      {:ok, {refund, charge}} -> {:ok, refund, charge}
      {:error, reason} -> {:error, reason}
    end
  end
end
