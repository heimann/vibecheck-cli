unless Code.ensure_loaded?(VibecheckSim),
  do: Code.require_file("support/vibecheck_sim.ex", __DIR__)

unless Code.ensure_loaded?(Payments.PropSupport),
  do: Code.require_file("support/prop_support.ex", __DIR__)

defmodule Payments.Properties.MoneyRoundTripTest do
  # Claim prop-amounts-round-trip. Every assertion says "claim violated".
  use ExUnit.Case, async: true
  # No ExUnit time limit: a few hundred cases on a busy machine can take
  # more than its default minute, which failed a ledger re-run that had
  # nothing wrong. The claim's own timeout_secs still bounds the run.
  @moduletag timeout: :infinity
  import StreamData
  import Payments.PropSupport
  alias Payments.Money

  test "amounts round-trip in every currency and extra digits are refused" do
    data = tuple({currency(), minor(), boolean()})

    VibecheckSim.check("amounts-round-trip", data, fn {cur, m, short?} ->
      VibecheckSim.label(cur)
      if m == 1, do: VibecheckSim.label("edge:one")
      if m == max_minor(), do: VibecheckSim.label("edge:max")
      s = amount_string(m, cur, short?)

      if Money.parse(s, cur) != {:ok, m},
        do: violated!("#{inspect(s)} #{cur} parsed as #{inspect(Money.parse(s, cur))}, not #{m}")

      # One more decimal place than the currency has is refused, never rounded.
      longer = Money.format(m, cur) <> if(Money.exponent(cur) == 0, do: ".0", else: "0")

      if Money.parse(longer, cur) != {:error, :too_many_decimals},
        do: violated!("#{inspect(longer)} #{cur} gave #{inspect(Money.parse(longer, cur))}")

      over = Money.format(m + max_minor(), cur)

      if Money.parse(over, cur) not in [{:error, :amount_too_large}, {:error, :invalid_amount}],
        do:
          violated!(
            "#{inspect(over)} #{cur}, over the maximum, gave #{inspect(Money.parse(over, cur))}"
          )

      true
    end)
  end
end
