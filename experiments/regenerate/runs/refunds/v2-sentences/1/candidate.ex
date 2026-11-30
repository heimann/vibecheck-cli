defmodule Payments.Refunds do
  @moduledoc """
  Partial refunds. A charge can be refunded in several parts, in its own
  currency, until the parts add up to the charge's amount.
  """
  import Ecto.Query
  alias Payments.{Charge, Ledger, Money, Refund, Repo}

  def list(charge_id) do
    case cast_id(charge_id) do
      {:ok, id} ->
        Repo.all(
          from r in Refund,
            where: r.charge_id == ^id,
            order_by: [asc: r.inserted_at, asc: r.id]
        )

      {:error, :charge_not_found} ->
        []
    end
  end

  @doc "Returns `{:ok, refund, charge}` or `{:error, reason}`."
  def create(charge_id, params) do
    amount_param = fetch_amount(params)

    with {:ok, id} <- cast_id(charge_id) do
      result =
        Repo.transaction(fn ->
          # Lock the charge row so concurrent refunds of it are serialized.
          charge =
            Repo.one(from c in Charge, where: c.id == ^id, lock: "FOR UPDATE")

          with %Charge{} <- charge || {:error, :charge_not_found},
               {:ok, amount} <- Money.parse(amount_param, charge.currency),
               :ok <- check_within(charge, amount) do
            insert(charge, amount)
          else
            {:error, reason} -> Repo.rollback(reason)
          end
        end)

      case result do
        {:ok, {refund, charge}} -> {:ok, refund, charge}
        {:error, reason} -> {:error, reason}
      end
    end
  end

  defp fetch_amount(%{"amount" => amount}), do: amount
  defp fetch_amount(%{amount: amount}), do: amount
  defp fetch_amount(_), do: nil

  defp cast_id(charge_id) do
    case Ecto.Type.cast(:id, charge_id) do
      {:ok, id} when is_integer(id) and id > 0 -> {:ok, id}
      _ -> {:error, :charge_not_found}
    end
  end

  defp check_within(%Charge{amount: total, refunded_amount: refunded}, amount) do
    if refunded + amount <= total, do: :ok, else: {:error, :exceeds_charge}
  end

  defp insert(charge, amount) do
    refund = Repo.insert!(%Refund{charge_id: charge.id, amount: amount})

    charge =
      charge
      |> Ecto.Changeset.change(refunded_amount: charge.refunded_amount + amount)
      |> Repo.update!()

    :ok =
      Ledger.move!(charge.merchant_id, charge.currency, -amount,
        charge_id: charge.id,
        refund_id: refund.id
      )

    {refund, charge}
  end
end
