defmodule VibecheckSimTest do
  use ExUnit.Case, async: false

  defp with_env(env, fun) do
    Enum.each(env, fn {k, v} -> System.put_env(k, v) end)

    try do
      fun.()
    after
      Enum.each(env, fn {k, _} -> System.delete_env(k) end)
    end
  end

  defp read_report(path) do
    path |> File.read!() |> String.split("\n", trim: true) |> Enum.map(&Jason.decode!/1)
  end

  defp tmp(name) do
    dir = Path.join(System.tmp_dir!(), "vcsim-#{System.unique_integer([:positive])}")
    File.mkdir_p!(dir)
    Path.join(dir, name)
  end

  # The same known values the Rust crate's digest tests check (from sha256sum).
  test "seeds and chains match the Rust harness" do
    assert VibecheckSim.property_seed(42, "sorts") == 0x4D9A9F16
    assert VibecheckSim.chain_start() ==
             "273f9ea66803a9298974789a5281531ce0aa478052032e7c507eba7290aa4d15"
  end

  test "a passing property reports cases, labels and checkpoints" do
    report = tmp("r.jsonl")

    with_env(
      [{"VIBECHECK_SIM_REPORT", report}, {"VIBECHECK_SIM_SEED", "7"}, {"VIBECHECK_SIM_CASES", "200"}],
      fn ->
        VibecheckSim.check("reverse-twice", StreamData.list_of(StreamData.integer()), fn xs ->
          VibecheckSim.label(if xs == [], do: "empty", else: "nonempty")
          Enum.reverse(Enum.reverse(xs)) == xs
        end)
      end
    )

    [start, finish] = read_report(report)
    assert start["seed"] == to_string(VibecheckSim.property_seed(7, "reverse-twice"))
    assert finish["passed"] == 200
    assert finish["labels"]["empty"] + finish["labels"]["nonempty"] == 200
    assert Map.keys(finish["checkpoints"]) |> Enum.sort() == ["1", "10", "100"]
  end

  test "a failure shrinks, is reported, and replays from the kept entry" do
    report = tmp("r.jsonl")
    env = [{"VIBECHECK_SIM_REPORT", report}, {"VIBECHECK_SIM_SEED", "3"}, {"VIBECHECK_SIM_CASES", "1000"}]
    buggy = fn n -> n < 300 end
    gen = StreamData.integer(0..1000)

    assert_raise ExUnit.AssertionError, ~r/shrunk/, fn ->
      with_env(env, fn -> VibecheckSim.check("small", gen, buggy) end)
    end

    failure = report |> read_report() |> Enum.find(&(&1["t"] == "failure"))
    assert failure["input"] == "300"

    entry = %{
      property: "small",
      id: VibecheckSim.regression_id("small", failure["replay"]),
      replay: failure["replay"],
      input: failure["input"],
      message: failure["message"],
      seed: failure["seed"]
    }

    regs = tmp("k.sim-regressions.jsonl")
    File.write!(regs, Jason.encode!(entry) <> "\n")
    report2 = tmp("r2.jsonl")

    env2 = [
      {"VIBECHECK_SIM_REPORT", report2},
      {"VIBECHECK_SIM_SEED", "3"},
      {"VIBECHECK_SIM_CASES", "10"},
      {"VIBECHECK_SIM_REGRESSIONS", regs}
    ]

    assert_raise ExUnit.AssertionError, ~r/kept failure/, fn ->
      with_env(env2, fn -> VibecheckSim.check("small", gen, buggy) end)
    end

    assert report2 |> read_report() |> Enum.find(&(&1["t"] == "regression")) |> Map.get("outcome") == "fail"

    report3 = tmp("r3.jsonl")
    env3 = List.keyreplace(env2, "VIBECHECK_SIM_REPORT", 0, {"VIBECHECK_SIM_REPORT", report3})
    with_env(env3, fn -> VibecheckSim.check("small", gen, fn _ -> true end) end)
    assert report3 |> read_report() |> Enum.find(&(&1["t"] == "regression")) |> Map.get("outcome") == "pass"
  end
end
