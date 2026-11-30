defmodule PaymentsWeb.ChargeJSON do
  alias Payments.Money

  def render(charge) do
    %{
      id: charge.id,
      merchant_id: charge.merchant_id,
      amount: Money.format(charge.amount, charge.currency),
      refunded: Money.format(charge.refunded_amount, charge.currency),
      currency: charge.currency
    }
  end
end
