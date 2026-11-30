defmodule VibecheckSim.MixProject do
  use Mix.Project

  def project do
    [
      app: :vibecheck_sim,
      version: "0.1.0",
      elixir: "~> 1.15",
      deps: [{:stream_data, "~> 1.1"}, {:jason, "~> 1.4"}]
    ]
  end

  def application, do: [extra_applications: [:crypto]]
end
