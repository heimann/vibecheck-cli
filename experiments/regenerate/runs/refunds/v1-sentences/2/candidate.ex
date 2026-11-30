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
  def create(charge_id, params) when is_integer(charge_id) and is_map(params) do
    result =
      Repo.transaction(fn ->
        # Lock the charge row so concurrent refunds of it are serialized and
        # each one sees the refunds committed before it.
        charge =
          Repo.one(from c in Charge, where: c.id == ^charge_id, lock: "FOR UPDATE")

        with %Charge{} <- charge || {:error, :charge_not_found},
             :ok <- check_currency(params, charge.currency),
             {:ok, amount} <- Money.parse(params["amount"], charge.currency),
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

    case result do
      {:ok, {refund, charge}} -> {:ok, refund, charge}
      {:error, reason} -> {:error, reason}
    end
  end

  def create(_charge_id, params) when is_map(params), do: {:error, :charge_not_found}

  def create(_charge_id, _params), do: {:error, :invalid_amount}

  # A refund is always in its charge's currency. A request may omit the
  # currency; if it names one, it must be the charge's.
  defp check_currency(%{"currency" => currency}, charge_currency) when is_binary(currency) do
    if String.upcase(currency) == charge_currency,
      do: :ok,
      else: {:error, :currency_mismatch}
  end

  defp check_currency(%{"currency" => nil}, _charge_currency), do: :ok
  defp check_currency(%{"currency" => _}, _charge_currency), do: {:error, :currency_mismatch}
  defp check_currency(_params, _charge_currency), do: :ok
end
