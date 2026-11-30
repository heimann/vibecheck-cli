defmodule Payments.PropSupport do
  @moduledoc """
  Helpers for the property tests in test/properties/. They aim at the places
  the example tests and the ledger simulation do not: amounts right at a limit,
  every currency, and many requests on one charge or one key at the same time,
  some of them killed halfway.
  """
  import StreamData
  alias Payments.{Money, Repo}

  @max_minor 1_000_000_000_000

  def max_minor, do: @max_minor

  @doc "Any supported currency."
  def currency, do: member_of(Money.currencies())

  @doc "A positive amount in minor units, biased toward the edges: 1, the maximum, and small amounts."
  def minor(max \\ @max_minor) do
    frequency([
      {1, constant(1)},
      {1, constant(max)},
      {3, integer(1..min(max, 5000))},
      {3, integer(1..max)}
    ])
  end

  @doc """
  The amount as a request would write it: as `Money.format/2` writes it, or
  with trailing zeros dropped ("4" for "4.00"). Both must parse the same.
  """
  def amount_string(minor, currency, short?) do
    s = Money.format(minor, currency)

    if short? and String.contains?(s, ".") do
      s |> String.trim_trailing("0") |> String.trim_trailing(".")
    else
      s
    end
  end

  @doc "Empties every table, committed for real. Call at the start of each case."
  def empty_tables! do
    Repo.query!("TRUNCATE ledger_entries, refunds, charges, accounts, merchants RESTART IDENTITY")
  end

  @doc "Raises the claim's failure text when the audit finds anything."
  def audit_clean!(context) do
    case Payments.Audit.run() do
      %{violations: []} -> :ok
      %{violations: v} -> violated!("the audit found #{inspect(v)} after #{context}")
    end
  end

  def violated!(what) do
    raise ExUnit.AssertionError, message: "claim violated: #{what}"
  end

  @doc """
  Runs each function in its own process at the same time. A request marked
  `kill: ms` is killed that many milliseconds after it starts, which is a
  client that hangs up or a node that dies mid-request. Returns each result,
  `:killed`, or `{:crashed, reason}`, in order.
  """
  def at_once(requests) do
    parent = self()
    go = make_ref()

    procs =
      for {fun, kill} <- requests do
        {pid, ref} =
          spawn_monitor(fn ->
            use_real_pool()

            receive do
              ^go -> :ok
            end

            result =
              try do
                fun.()
              rescue
                e -> {:crashed, Exception.message(e)}
              end

            send(parent, {self(), :result, result})
          end)

        {pid, ref, kill}
      end

    Enum.each(procs, fn {pid, _, _} -> send(pid, go) end)

    for {pid, _, ms} <- procs, is_integer(ms) do
      spawn(fn ->
        Process.sleep(ms)
        Process.exit(pid, :kill)
      end)
    end

    for {pid, ref, _} <- procs do
      receive do
        {^pid, :result, result} ->
          Process.demonitor(ref, [:flush])
          result

        {:DOWN, ^ref, :process, ^pid, :killed} ->
          :killed

        {:DOWN, ^ref, :process, ^pid, reason} ->
          {:crashed, inspect(reason)}
      after
        30_000 -> violated!("a request hung for 30 seconds")
      end
    end
  end

  @pool :payments_props_real_pool

  @doc """
  Lets a property's requests commit for real, so they really race. They run
  on a connection pool of the kind production uses, not the test sandbox's,
  so a caller that dies is cleaned up the way it would be in production.
  Every process that talks to the database must call `use_real_pool/0`.
  """
  def real_commits do
    unless Process.whereis(@pool) do
      config =
        Keyword.merge(Repo.config(),
          name: @pool,
          pool: DBConnection.ConnectionPool,
          pool_size: 10
        )

      # Unlinked, so it outlives the test process and serves on_exit too.
      {:ok, pid} = Repo.start_link(config)
      Process.unlink(pid)
    end

    use_real_pool()
    ExUnit.Callbacks.on_exit(fn -> Repo.put_dynamic_repo(@pool) && empty_tables!() end)
  end

  def use_real_pool, do: Repo.put_dynamic_repo(@pool)

  @doc """
  Waits until no other connection is still running a statement. A caller
  killed while its COMMIT was already on the way is reported dead before the
  database finishes, so its refund can land a moment later; checking before
  then would compare a refund list read before it with a charge read after.

  Every caller has ended by now, so a connection still busy belongs to a
  dead one. The database library runs a query in the caller's own process,
  so a caller killed halfway leaves its connection open, idle inside a
  transaction or "active" with half a query sent, until the library
  notices and closes it. Under heavy load that has taken over 30 seconds.
  After 30 seconds they are ended. That is one more crash: what a
  connection already committed stays, the rest rolls back, and the
  property then checks what the database really stored. A request
  that hangs while its caller lives is caught by `at_once` instead.
  Returns whether anything was still running.
  """
  def settle! do
    running = fn ->
      Repo.query!(
        "SELECT pid, state, left(query, 120) FROM pg_stat_activity " <>
          "WHERE datname = current_database() AND pid <> pg_backend_pid() " <>
          "AND backend_type = 'client backend' AND state IN ('active', 'idle in transaction')"
      ).rows
    end

    late =
      Enum.reduce_while(1..3000, false, fn _, late ->
        if running.() == [], do: {:halt, late}, else: Process.sleep(10) && {:cont, true}
      end)

    case running.() do
      [] ->
        :ok

      left ->
        VibecheckSim.label("fault:orphaned-connection")
        for [pid, _, _] <- left, do: Repo.query!("SELECT pg_terminate_backend($1, 5000)", [pid])

        if running.() != [],
          do: violated!("connections still open after ending them: #{inspect(running.())}")
    end

    late
  end
end
