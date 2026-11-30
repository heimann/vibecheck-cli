defmodule Payments.Fixtures do
  alias Payments.{Charges, Merchant, Repo}

  def merchant!(name \\ "Acme"), do: Repo.insert!(%Merchant{name: name})

  def charge!(merchant, amount, currency, key \\ nil) do
    {:ok, charge, _} =
      Charges.create(merchant.id, %{"amount" => amount, "currency" => currency}, key)

    charge
  end

  @doc "The books recomputed from raw rows; any violation breaks balances-reconcile."
  def assert_audit_clean! do
    case Payments.Audit.run() do
      %{violations: []} ->
        :ok

      %{violations: violations} ->
        raise ExUnit.AssertionError,
          message: "claim violated: the audit found #{inspect(violations)}"
    end
  end

  @doc """
  For tests that need real concurrency: the SQL sandbox runs every process
  through one connection, which would serialize the very race under test. So
  these tests commit for real and empty the tables afterwards. They must not be
  async. The cleanup is registered with on_exit, so it still runs when a
  crashing task takes the test process down with it.
  """
  def with_real_commits(fun) do
    ExUnit.Callbacks.on_exit(fn ->
      Ecto.Adapters.SQL.Sandbox.mode(Repo, :auto)

      Repo.query!(
        "TRUNCATE ledger_entries, refunds, charges, accounts, merchants RESTART IDENTITY"
      )

      Ecto.Adapters.SQL.Sandbox.mode(Repo, :manual)
    end)

    Ecto.Adapters.SQL.Sandbox.mode(Repo, :auto)
    fun.()
  end
end
