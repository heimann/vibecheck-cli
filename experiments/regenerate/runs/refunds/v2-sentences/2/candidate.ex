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

      :error ->
        []
    end
  end

  @doc "Returns `{:ok, refund, charge}` or `{:error, reason}`."
  def create(charge_id, params) do
    # Only the amount is read; it is always in the charge's currency.
    amount = amount_param(params)

    result =
      Repo.transaction(fn ->
        with {:ok, charge} <- lock_charge(charge_id),
             {:ok, minor} <- Money.parse(amount, charge.currency),
             :ok <- check_within_charge(charge, minor) do
          refund!(charge, minor)
        else
          {:error, reason} -> Repo.rollback(reason)
        end
      end)

    case result do
      {:ok, {refund, charge}} -> {:ok, refund, charge}
      {:error, reason} -> {:error, reason}
    end
  end

  defp amount_param(%{"amount" => amount}), do: amount
  defp amount_param(_), do: nil

  defp cast_id(id) do
    case Ecto.Type.cast(:id, id) do
      {:ok, id} when is_integer(id) -> {:ok, id}
      _ -> :error
    end
  end

  # The row lock serializes concurrent refunds of one charge, so each sees the
  # refunded amount the previous one committed.
  defp lock_charge(charge_id) do
    with {:ok, id} <- cast_id(charge_id),
         %Charge{} = charge <- Repo.one(from c in Charge, where: c.id == ^id, lock: "FOR UPDATE") do
      {:ok, charge}
    else
      _ -> {:error, :charge_not_found}
    end
  end

  defp check_within_charge(charge, minor) do
    if charge.refunded_amount + minor <= charge.amount,
      do: :ok,
      else: {:error, :exceeds_charge}
  end

  defp refund!(charge, minor) do
    refund = Repo.insert!(%Refund{charge_id: charge.id, amount: minor})

    charge =
      charge
      |> Ecto.Changeset.change(refunded_amount: charge.refunded_amount + minor)
      |> Repo.update!()

    :ok =
      Ledger.move!(charge.merchant_id, charge.currency, -minor,
        charge_id: charge.id,
        refund_id: refund.id
      )

    {refund, charge}
  end
end
