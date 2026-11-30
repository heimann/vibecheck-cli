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
    amount_param = if is_map(params), do: Map.get(params, "amount"), else: nil

    Repo.transaction(fn ->
      # Lock the charge row so concurrent refunds of one charge are serialized.
      charge =
        Repo.one(from c in Charge, where: c.id == ^charge_id, lock: "FOR UPDATE")

      with %Charge{} <- charge || {:error, :charge_not_found},
           {:ok, amount} <- Money.parse(amount_param, charge.currency),
           true <- charge.refunded_amount + amount <= charge.amount || {:error, :exceeds_charge} do
        refund = Repo.insert!(%Refund{charge_id: charge.id, amount: amount})

        {1, _} =
          Repo.update_all(from(c in Charge, where: c.id == ^charge.id),
            inc: [refunded_amount: amount],
            set: [updated_at: DateTime.utc_now()]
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
