defmodule Payments.Money do
  @moduledoc """
  Amounts are integers in a currency's minor unit (cents for USD, yen for JPY).
  The API takes and returns decimal strings in the major unit, such as "12.34".
  """

  # ISO 4217 minor-unit exponents for the currencies we support.
  @exponents %{"USD" => 2, "EUR" => 2, "GBP" => 2, "JPY" => 0, "KWD" => 3}

  # A single charge is at most 10^12 minor units, well inside a bigint.
  @max_minor 1_000_000_000_000

  def currencies, do: Map.keys(@exponents)

  def supported?(currency), do: Map.has_key?(@exponents, currency)

  def exponent(currency), do: Map.fetch!(@exponents, currency)

  @doc """
  Parses a positive decimal string into minor units. Refuses more decimal
  places than the currency has, rather than rounding.
  """
  def parse(amount, currency) when is_binary(amount) and is_binary(currency) do
    with true <- supported?(currency) || {:error, :unsupported_currency},
         {:ok, whole, frac} <- split(amount),
         exp = exponent(currency),
         true <- String.length(frac) <= exp || {:error, :too_many_decimals} do
      minor = String.to_integer(whole <> String.pad_trailing(frac, exp, "0"))

      cond do
        minor <= 0 -> {:error, :invalid_amount}
        minor > @max_minor -> {:error, :amount_too_large}
        true -> {:ok, minor}
      end
    end
  end

  def parse(_amount, _currency), do: {:error, :invalid_amount}

  defp split(amount) do
    case Regex.run(~r/\A(\d{1,13})(?:\.(\d+))?\z/, amount) do
      [_, whole, frac] -> {:ok, whole, frac}
      [_, whole] -> {:ok, whole, ""}
      nil -> {:error, :invalid_amount}
    end
  end

  @doc "Formats minor units as a decimal string in the major unit."
  def format(minor, currency) when is_integer(minor) do
    exp = exponent(currency)
    sign = if minor < 0, do: "-", else: ""
    digits = minor |> abs() |> Integer.to_string() |> String.pad_leading(exp + 1, "0")

    if exp == 0 do
      sign <> digits
    else
      {whole, frac} = String.split_at(digits, -exp)
      sign <> whole <> "." <> frac
    end
  end
end
