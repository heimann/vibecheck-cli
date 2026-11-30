defmodule Payments.Repo.Migrations.CreatePayments do
  use Ecto.Migration

  def change do
    create table(:merchants) do
      add :name, :string, null: false
      timestamps(type: :utc_datetime_usec)
    end

    # One account per (owner, kind, currency). `external` is the outside world
    # (card networks); `merchant` accounts belong to a merchant.
    create table(:accounts) do
      add :merchant_id, references(:merchants, on_delete: :restrict)
      add :kind, :string, null: false
      add :currency, :string, size: 3, null: false
      add :balance, :bigint, null: false, default: 0
      timestamps(type: :utc_datetime_usec)
    end

    create unique_index(:accounts, [:merchant_id, :kind, :currency], nulls_distinct: false)

    create table(:charges) do
      add :merchant_id, references(:merchants, on_delete: :restrict), null: false
      add :amount, :bigint, null: false
      add :currency, :string, size: 3, null: false
      add :refunded_amount, :bigint, null: false, default: 0
      add :idempotency_key, :string
      add :request_hash, :string
      timestamps(type: :utc_datetime_usec)
    end

    create constraint(:charges, :amount_positive, check: "amount > 0")

    create table(:refunds) do
      add :charge_id, references(:charges, on_delete: :restrict), null: false
      add :amount, :bigint, null: false
      timestamps(type: :utc_datetime_usec)
    end

    create constraint(:refunds, :amount_positive, check: "amount > 0")
    create index(:refunds, [:charge_id])

    create table(:ledger_entries) do
      add :account_id, references(:accounts, on_delete: :restrict), null: false
      add :amount, :bigint, null: false
      add :currency, :string, size: 3, null: false
      add :charge_id, references(:charges, on_delete: :restrict)
      add :refund_id, references(:refunds, on_delete: :restrict)
      timestamps(type: :utc_datetime_usec, updated_at: false)
    end

    create index(:ledger_entries, [:account_id])
    create index(:ledger_entries, [:charge_id])
  end
end
