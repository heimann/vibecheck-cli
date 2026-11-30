defmodule Payments.Repo.Migrations.AddPaymentGuards do
  use Ecto.Migration

  # The database's own backstops for two claims: a charge's refunds never pass
  # its amount, and one idempotency key per merchant is one charge.
  def change do
    create constraint(:charges, :refunded_within_amount,
             check: "refunded_amount >= 0 AND refunded_amount <= amount"
           )

    create unique_index(:charges, [:merchant_id, :idempotency_key])
  end
end
