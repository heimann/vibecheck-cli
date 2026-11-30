defmodule Payments.Refunds do
  @moduledoc """
  Partial refunds. A charge can be refunded in several parts, in its own
  currency, until the parts add up to the charge's amount.
  """
  import Ecto.Query
  alias Payments.{Charge, Ledger, Money, Refund, Repo}

  @doc "The refunds of a charge, oldest first. Amounts are in the charge's currency's minor unit."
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
      # Lock the charge row so concurrent refunds of it are serialized and
      # each sees the refunded amount the previous one committed.
      charge =
        Repo.one(from c in Charge, where: c.id == ^charge_id, lock: "FOR UPDATE")

      with {:ok, charge} <- found(charge),
           :ok <- check_currency(params, charge.currency),
           {:ok, amount} <- Money.parse(params["amount"], charge.currency),
           :ok <- check_remaining(charge, amount) do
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
      else
        {:error, reason} -> Repo.rollback(reason)
      end
    end)
    |> case do
      {:ok, {refund, charge}} -> {:ok, refund, charge}
      {:error, reason} -> {:error, reason}
    end
  end

  defp found(nil), do: {:error, :charge_not_found}
  defp found(%Charge{} = charge), do: {:ok, charge}

  # A refund is always in the charge's currency; a request naming another
  # currency is refused rather than converted.
  defp check_currency(%{"currency" => currency}, charge_currency) when is_binary(currency) do
    if String.upcase(currency) == charge_currency,
      do: :ok,
      else: {:error, :currency_mismatch}
  end

  defp check_currency(%{"currency" => nil}, _charge_currency), do: :ok
  defp check_currency(%{"currency" => _}, _charge_currency), do: {:error, :currency_mismatch}
  defp check_currency(_params, _charge_currency), do: :ok

  defp check_remaining(%Charge{amount: total, refunded_amount: refunded}, amount) do
    if refunded + amount <= total, do: :ok, else: {:error, :exceeds_charge}
  end
end
