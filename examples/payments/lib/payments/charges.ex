defmodule Payments.Charges do
  @moduledoc """
  Charges move money from the outside world into a merchant's balance.

  Idempotency keys and what a repeated request gets are in
  `Payments.Idempotency`.
  """
  import Ecto.Changeset
  alias Payments.{Charge, Idempotency, IdempotencyKey, Ledger, Money, Repo}

  def get(id), do: Repo.get(Charge, id)

  @doc """
  Returns `{:ok, charge, :created | :replayed}` or `{:error, reason}`.
  """
  def create(merchant_id, params, idempotency_key \\ nil) do
    with {:ok, currency} <- fetch_currency(params),
         {:ok, amount} <- Money.parse(params["amount"], currency),
         :ok <- IdempotencyKey.check(idempotency_key) do
      hash = Idempotency.request_hash(amount, currency)

      case Idempotency.replay(merchant_id, idempotency_key, hash) do
        :none -> insert(merchant_id, amount, currency, idempotency_key, hash)
        found -> found
      end
    end
  end

  defp fetch_currency(%{"currency" => currency}) when is_binary(currency) do
    currency = String.upcase(currency)
    if Money.supported?(currency), do: {:ok, currency}, else: {:error, :unsupported_currency}
  end

  defp fetch_currency(_), do: {:error, :unsupported_currency}

  defp insert(merchant_id, amount, currency, key, hash) do
    changeset =
      %Charge{}
      |> change(
        merchant_id: merchant_id,
        amount: amount,
        currency: currency,
        idempotency_key: key,
        request_hash: hash
      )
      |> foreign_key_constraint(:merchant_id)

    result =
      Repo.transaction(fn ->
        with {:ok, charge} <- Idempotency.insert(changeset) do
          :ok = Ledger.move!(merchant_id, currency, amount, charge_id: charge.id)

          charge
        else
          {:error, changeset} -> Repo.rollback(changeset)
        end
      end)

    case result do
      {:ok, charge} ->
        {:ok, charge, :created}

      {:error, %Ecto.Changeset{errors: errors}} ->
        cond do
          Idempotency.raced?(errors) -> Idempotency.replay(merchant_id, key, hash)
          Keyword.has_key?(errors, :merchant_id) -> {:error, :merchant_not_found}
        end
    end
  end
end
