defmodule Payments.Idempotency do
  @moduledoc """
  Idempotency keys, scoped to a merchant. Repeating a request with the same
  key and the same amount and currency returns the original charge without
  moving money again. The same key with a different amount or currency is
  refused. When two requests with one key race, the database's unique index
  lets one insert win and the other replays it.
  """
  import Ecto.Changeset
  alias Payments.{Charge, Repo}

  def request_hash(amount, currency) do
    :crypto.hash(:sha256, "#{amount}|#{currency}") |> Base.encode16(case: :lower)
  end

  @doc "The earlier charge for this key, `:none`, or a conflict."
  def replay(_merchant_id, nil, _hash), do: :none

  def replay(merchant_id, key, hash) do
    case Repo.get_by(Charge, merchant_id: merchant_id, idempotency_key: key) do
      nil -> :none
      %Charge{request_hash: ^hash} = charge -> {:ok, charge, :replayed}
      %Charge{} -> {:error, :idempotency_conflict}
    end
  end

  @doc """
  Inserts a charge, turning a lost race on its key (the unique index) into a
  changeset error instead of a crash.
  """
  def insert(changeset) do
    changeset
    |> unique_constraint(:idempotency_key, name: :charges_merchant_id_idempotency_key_index)
    |> Repo.insert()
  end

  @doc "Whether an insert lost the race to a request with the same key."
  def raced?(errors), do: Keyword.has_key?(errors, :idempotency_key)
end
