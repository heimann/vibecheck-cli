# A sample property suite: `vibecheck-sim run -- mix run examples/sort.exs`.
VibecheckSim.check("sort-is-ordered", StreamData.list_of(StreamData.integer()), fn xs ->
  VibecheckSim.label(if length(xs) > 10, do: "long", else: "short")
  sorted = Enum.sort(xs)
  sorted |> Enum.chunk_every(2, 1, :discard) |> Enum.all?(fn [a, b] -> a <= b end)
end)
