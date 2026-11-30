defmodule PaymentsWeb.RefundListController do
  use PaymentsWeb, :controller
  alias Payments.{Charges, Money, Refunds}
  alias PaymentsWeb.ApiErrors

  def index(conn, %{"charge_id" => charge_id}) do
    case Charges.get(charge_id) do
      nil ->
        ApiErrors.send_error(conn, :charge_not_found)

      charge ->
        refunds =
          for refund <- Refunds.list(charge.id) do
            %{id: refund.id, amount: Money.format(refund.amount, charge.currency)}
          end

        json(conn, %{charge_id: charge.id, currency: charge.currency, refunds: refunds})
    end
  end
end
