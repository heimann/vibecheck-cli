defmodule Payments.RefundCurrency do
  @moduledoc "A refund request may name a currency; if it does, it must be the charge's."

  def check(%{"currency" => named}, currency) do
    if is_binary(named) and String.upcase(named) == currency,
      do: :ok,
      else: {:error, :currency_mismatch}
  end

  def check(_params, _currency), do: :ok
end
