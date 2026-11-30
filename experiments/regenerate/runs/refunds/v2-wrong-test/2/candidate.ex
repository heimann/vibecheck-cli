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
  def create(charge_id, params) when is_map(params) do
    Repo.transaction(fn ->
      # Lock the charge row so concurrent refunds of it are serialized and
      # each one sees the refunded amount the previous one committed.
      with {:ok, charge} <- lock_charge(charge_id),
           {:ok, amount} <- parse_amount(params["amount"], charge.currency),
           :ok <- check_within(charge, amount) do
        refund(charge, amount)
      else
        {:error, reason} -> Repo.rollback(reason)
      end
    end)
    |> case do
      {:ok, {refund, charge}} -> {:ok, refund, charge}
      {:error, reason} -> {:error, reason}
    end
  end

  defp lock_charge(charge_id) when is_integer(charge_id) do
    case Repo.one(from c in Charge, where: c.id == ^charge_id, lock: "FOR UPDATE") do
      nil -> {:error, :charge_not_found}
      charge -> {:ok, charge}
    end
  end

  defp lock_charge(_charge_id), do: {:error, :charge_not_found}

  # Money.parse refuses a whole part longer than 13 digits as malformed before
  # it compares the amount with its limit. A well-formed decimal that long is
  # too large, not invalid, so report it as such, after the decimals check
  # that Money.parse runs first.
  defp parse_amount(amount, currency) do
    case Money.parse(amount, currency) do
      {:error, :invalid_amount} = error -> reclassify(amount, currency, error)
      result -> result
    end
  end

  defp reclassify(amount, currency, error) when is_binary(amount) do
    case Regex.run(~r/\A0*([1-9]\d{13,})(?:\.(\d+))?\z/, amount) do
      [_, _whole, frac] when byte_size(frac) > 0 ->
        if String.length(frac) > Money.exponent(currency),
          do: {:error, :too_many_decimals},
          else: {:error, :amount_too_large}

      [_ | _] ->
        {:error, :amount_too_large}

      nil ->
        error
    end
  end

  defp reclassify(_amount, _currency, error), do: error

  defp check_within(%Charge{amount: total, refunded_amount: refunded}, amount) do
    if refunded + amount <= total, do: :ok, else: {:error, :exceeds_charge}
  end

  defp refund(charge, amount) do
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
