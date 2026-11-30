defmodule Payments.Merchant do
  use Ecto.Schema

  schema "merchants" do
    field :name, :string
    timestamps(type: :utc_datetime_usec)
  end
end

defmodule Payments.Account do
  use Ecto.Schema

  schema "accounts" do
    belongs_to :merchant, Payments.Merchant
    field :kind, :string
    field :currency, :string
    field :balance, :integer, default: 0
    timestamps(type: :utc_datetime_usec)
  end
end

defmodule Payments.Charge do
  use Ecto.Schema

  schema "charges" do
    belongs_to :merchant, Payments.Merchant
    field :amount, :integer
    field :currency, :string
    field :refunded_amount, :integer, default: 0
    field :idempotency_key, :string
    field :request_hash, :string
    has_many :refunds, Payments.Refund
    timestamps(type: :utc_datetime_usec)
  end
end

defmodule Payments.Refund do
  use Ecto.Schema

  schema "refunds" do
    belongs_to :charge, Payments.Charge
    field :amount, :integer
    timestamps(type: :utc_datetime_usec)
  end
end

defmodule Payments.LedgerEntry do
  use Ecto.Schema

  schema "ledger_entries" do
    belongs_to :account, Payments.Account
    field :amount, :integer
    field :currency, :string
    belongs_to :charge, Payments.Charge
    belongs_to :refund, Payments.Refund
    timestamps(type: :utc_datetime_usec, updated_at: false)
  end
end
