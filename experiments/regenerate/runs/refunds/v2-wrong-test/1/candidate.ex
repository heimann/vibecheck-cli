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
    result =
      Repo.transaction(fn ->
        # Lock the charge so concurrent refunds of it are checked one at a time.
        with {:ok, charge} <- lock_charge(charge_id),
             {:ok, amount} <- parse_amount(Map.get(params, "amount"), charge.currency),
             :ok <- check_limit(charge, amount) do
          refund(charge, amount)
        else
          {:error, reason} -> Repo.rollback(reason)
        end
      end)

    case result do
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

  # Money.parse only reads up to 13 whole digits and calls anything longer
  # invalid. A well-formed decimal with a longer whole part is a number, just
  # too large, so it is handed to Money.parse as the largest whole part it
  # reads; that keeps Money.parse's own reasons and their order (too many
  # decimals before too large). Leading zeros do not make a number large.
  defp parse_amount(amount, currency) when is_binary(amount) do
    case Regex.run(~r/\A(\d{14,})(\.\d+)?\z/, amount) do
      [_, whole | frac] ->
        whole =
          case String.trim_leading(whole, "0") do
            "" -> "0"
            short when byte_size(short) <= 13 -> short
            _long -> "9999999999999"
          end

        Money.parse(whole <> Enum.join(frac), currency)

      nil ->
        Money.parse(amount, currency)
    end
  end

  defp parse_amount(amount, currency), do: Money.parse(amount, currency)

  defp check_limit(charge, amount) do
    if charge.refunded_amount + amount <= charge.amount,
      do: :ok,
      else: {:error, :exceeds_charge}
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
