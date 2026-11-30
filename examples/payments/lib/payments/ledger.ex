defmodule Payments.Ledger do
  @moduledoc """
  Double-entry ledger. Every posting is a list of entries that sums to zero in
  one currency, and each entry moves its account's cached balance in the same
  database transaction.
  """
  import Ecto.Query
  alias Payments.{Account, LedgerEntry, Repo}

  @doc "The account for a merchant in a currency, or the shared external account when merchant_id is nil."
  def account!(merchant_id, kind, currency) do
    Repo.insert!(
      %Account{merchant_id: merchant_id, kind: kind, currency: currency},
      on_conflict: :nothing,
      conflict_target: [:merchant_id, :kind, :currency]
    )

    query =
      from a in Account,
        where: a.kind == ^kind and a.currency == ^currency

    query =
      if merchant_id,
        do: where(query, [a], a.merchant_id == ^merchant_id),
        else: where(query, [a], is_nil(a.merchant_id))

    Repo.one!(query)
  end

  @doc """
  Posts entries `[{account, amount}]` with the given links. Must run inside a
  transaction. Raises unless the entries sum to zero and share one currency.
  """
  def post!(entries, currency, links) do
    0 = entries |> Enum.map(&elem(&1, 1)) |> Enum.sum()
    true = Enum.all?(entries, fn {account, _} -> account.currency == currency end)
    true = Repo.in_transaction?()
    now = DateTime.utc_now()

    # Lock accounts in id order so concurrent postings cannot deadlock.
    for {account, amount} <- Enum.sort_by(entries, fn {account, _} -> account.id end) do
      Repo.insert!(%LedgerEntry{
        account_id: account.id,
        amount: amount,
        currency: currency,
        charge_id: links[:charge_id],
        refund_id: links[:refund_id],
        inserted_at: now
      })

      {1, _} =
        Repo.update_all(from(a in Account, where: a.id == ^account.id),
          inc: [balance: amount],
          set: [updated_at: now]
        )
    end

    :ok
  end

  @doc """
  Moves `amount` from the outside world into a merchant's balance; a negative
  amount moves it back out, as a refund does.
  """
  def move!(merchant_id, currency, amount, links) do
    external = account!(nil, "external", currency)
    merchant = account!(merchant_id, "merchant", currency)
    post!([{external, -amount}, {merchant, amount}], currency, links)
  end

  def balance(merchant_id, currency) do
    Repo.one(
      from a in Account,
        where: a.merchant_id == ^merchant_id and a.kind == "merchant" and a.currency == ^currency,
        select: a.balance
    ) || 0
  end
end
