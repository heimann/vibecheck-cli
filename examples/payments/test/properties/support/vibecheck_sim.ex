# A copy of simulation/adapters/stream_data/lib/vibecheck_sim.ex, so this app
# still runs when its directory is copied into a repository of its own.

defmodule VibecheckSim do
  @moduledoc """
  vibecheck-sim adapter for StreamData. A property checked with `check/3`
  runs with the seed and case count `vibecheck-sim run` passes, replays the
  kept failures, and appends the `vibecheck/sim-report/v1` lines the driver
  judges. Outside the driver it runs as an ordinary test (seed 0, 100 cases).

  The predicate gets one generated value and returns `true` or `:ok` to pass,
  `:discard` to throw the case away, and `false` or raises to fail. Call
  `label/1` inside it to count the case for `--cover` rules.

  StreamData's generation size starts at 1 and grows by one per case, like
  `ExUnitProperties`. Discarded cases count toward StreamData's runs, so a
  property that discards many passes fewer than the cases asked for, and the
  driver's `--min-cases` rule notices.

  See `simulation/README.md`.
  """

  @runner "vibecheck-sim-stream-data"
  @max_shrinking_steps 2000

  def runner, do: @runner

  @doc "First 8 hex digits of sha256(\"<base>:<name>\"), as in the Rust crate."
  def property_seed(base, name) do
    <<seed::32, _::binary>> = :crypto.hash(:sha256, "#{base}:#{name}")
    seed
  end

  def chain_start, do: sha256("vibecheck-sim/v1")
  defp chain_next(prev, rendered), do: sha256(prev <> "\n" <> rendered)
  defp sha256(s), do: Base.encode16(:crypto.hash(:sha256, s), case: :lower)

  @doc "First 16 hex digits of sha256(property <> \"\\n\" <> canonical replay)."
  def regression_id(property, replay) do
    binary_part(sha256(property <> "\n" <> canonical(replay)), 0, 16)
  end

  defp canonical(map) when is_map(map) do
    body =
      map
      |> Enum.map(fn {k, v} -> {to_string(k), v} end)
      |> Enum.sort()
      |> Enum.map_join(",", fn {k, v} -> Jason.encode!(k) <> ":" <> canonical(v) end)

    "{" <> body <> "}"
  end

  defp canonical(list) when is_list(list),
    do: "[" <> Enum.map_join(list, ",", &canonical/1) <> "]"

  defp canonical(other), do: Jason.encode!(other)

  defp checkpoint?(n), do: checkpoint?(n, 1)
  defp checkpoint?(n, k) when k < n, do: checkpoint?(n, k * 10)
  defp checkpoint?(n, k), do: k == n

  @doc "Counts the case being run under `name`, for `--cover` rules."
  def label(name) do
    case Process.get(:vibecheck_sim_labels) do
      nil -> :ok
      set -> Process.put(:vibecheck_sim_labels, MapSet.put(set, to_string(name)))
    end
  end

  defp render(value), do: inspect(value, limit: :infinity, printable_limit: :infinity)

  defp settings do
    num = fn name, default ->
      case System.get_env(name) do
        nil -> default
        "" -> default
        v -> if v =~ ~r/^\d+$/, do: v, else: raise("#{name}=#{inspect(v)} is not a number")
      end
    end

    kept =
      (System.get_env("VIBECHECK_SIM_REGRESSIONS") || "")
      |> String.split(":", trim: true)
      |> Enum.flat_map(fn path ->
        path
        |> File.read!()
        |> String.split("\n", trim: true)
        |> Enum.map(&Jason.decode!/1)
        |> Enum.map(fn e ->
          if e["id"] != regression_id(e["property"], e["replay"]),
            do: raise("#{path}: id #{e["id"]} does not match its replay data")

          e
        end)
      end)

    %{
      base: num.("VIBECHECK_SIM_SEED", "0"),
      cases: String.to_integer(num.("VIBECHECK_SIM_CASES", "100")),
      report: System.get_env("VIBECHECK_SIM_REPORT"),
      kept: kept
    }
  end

  # :pass, :discard, or {:fail, message}
  defp run(predicate, value) do
    case predicate.(value) do
      r when r in [true, :ok, nil] -> :pass
      :discard -> :discard
      false -> {:fail, "the property returned false"}
      other -> {:fail, "the property returned #{inspect(other)}"}
    end
  rescue
    e -> {:fail, Exception.message(e)}
  catch
    kind, reason -> {:fail, "#{kind}: #{inspect(reason)}"}
  end

  @doc """
  Checks `predicate` on values from `data`. Raises with the shrunk input when
  the property fails or a kept failure fails again.
  """
  def check(name, data, predicate) do
    s = settings()
    seed = property_seed(s.base, name)
    start = %{t: "start", property: name, runner: @runner, seed: to_string(seed), cases: s.cases}

    regressions =
      s.kept
      |> Enum.filter(&(&1["property"] == name))
      |> Enum.map(&replay(name, &1, predicate))

    Process.put(:vibecheck_sim_tally, %{
      passed: 0,
      failed: 0,
      discarded: 0,
      labels: %{},
      chain: chain_start(),
      checkpoints: %{},
      generating: true
    })

    result =
      StreamData.check_all(
        data,
        [
          initial_seed: {0, 0, seed},
          max_runs: s.cases,
          max_shrinking_steps: @max_shrinking_steps
        ],
        &step(&1, predicate)
      )

    tally = Process.delete(:vibecheck_sim_tally)

    failures =
      case result do
        {:ok, _} ->
          []

        {:error, %{shrunk_failure: {value, message}, nodes_visited: shrinks}} ->
          [
            %{
              t: "failure",
              property: name,
              seed: to_string(seed),
              case: tally.passed + 1,
              input: render(value),
              shrinks: shrinks,
              replay: %{term: Base.encode64(:erlang.term_to_binary(value))},
              message: message
            }
          ]
      end

    finish = %{
      t: "end",
      property: name,
      passed: tally.passed,
      discarded: tally.discarded,
      failed: tally.failed,
      labels: tally.labels,
      digest: tally.chain,
      checkpoints: tally.checkpoints
    }

    lines = [start] ++ regressions ++ failures ++ [finish]

    if s.report do
      File.write!(s.report, Enum.map(lines, &[Jason.encode!(&1), "\n"]), [:append])
    end

    problems =
      Enum.flat_map(regressions, fn
        %{outcome: "pass"} -> []
        r -> ["kept failure #{r.id}: #{r[:message] || r.outcome}"]
      end) ++
        Enum.map(failures, fn f ->
          "#{name} failed on case #{f.case} (seed #{seed}), shrunk in #{f.shrinks} steps to:\n  #{f.input}\n  #{f.message}"
        end)

    if problems != [], do: raise(ExUnit.AssertionError, message: Enum.join(problems, "\n"))
    :ok
  end

  # One call from StreamData: a generated case, or a shrinking attempt once
  # the first failure is in. Only generated cases are counted.
  defp step(value, predicate) do
    tally = Process.get(:vibecheck_sim_tally)

    if tally.generating do
      Process.put(:vibecheck_sim_labels, MapSet.new())
      outcome = run(predicate, value)
      labels = Process.delete(:vibecheck_sim_labels)
      Process.put(:vibecheck_sim_tally, count(tally, value, outcome, labels))
    end

    case run_if_shrinking(tally, predicate, value) do
      {:fail, message} -> {:error, {value, message}}
      _ -> {:ok, nil}
    end
  end

  defp run_if_shrinking(%{generating: true}, _predicate, _value) do
    case Process.get(:vibecheck_sim_tally) do
      %{generating: false, last_failure: m} -> {:fail, m}
      _ -> :pass
    end
  end

  defp run_if_shrinking(_tally, predicate, value), do: run(predicate, value)

  defp count(tally, _value, :discard, _labels), do: %{tally | discarded: tally.discarded + 1}

  defp count(tally, value, outcome, labels) do
    chain = chain_next(tally.chain, render(value))
    n = tally.passed + tally.failed + 1

    checkpoints =
      if checkpoint?(n),
        do: Map.put(tally.checkpoints, to_string(n), chain),
        else: tally.checkpoints

    labels = Enum.reduce(labels, tally.labels, fn l, acc -> Map.update(acc, l, 1, &(&1 + 1)) end)
    tally = %{tally | chain: chain, checkpoints: checkpoints, labels: labels}

    case outcome do
      :pass ->
        %{tally | passed: tally.passed + 1}

      {:fail, m} ->
        tally |> Map.merge(%{failed: 1, generating: false}) |> Map.put(:last_failure, m)
    end
  end

  defp replay(name, entry, predicate) do
    base = %{t: "regression", property: name, id: entry["id"]}

    with %{"term" => term} <- entry["replay"],
         {:ok, bin} <- Base.decode64(term),
         {:ok, value} <- safe_term(bin) do
      case run(predicate, value) do
        :pass -> Map.put(base, :outcome, "pass")
        :discard -> Map.put(base, :outcome, "discard")
        {:fail, m} -> Map.merge(base, %{outcome: "fail", message: m})
      end
    else
      _ -> Map.merge(base, %{outcome: "fail", message: "replay data is not a StreamData term"})
    end
  end

  defp safe_term(bin) do
    {:ok, :erlang.binary_to_term(bin, [:safe])}
  rescue
    ArgumentError -> :error
  end
end
