defmodule Payments.Claims.RefundListTest do
  # Claim refund-list-is-complete: listing a charge's refunds returns every
  # refund of that charge and only those, oldest first, in its currency.
  use PaymentsWeb.ConnCase, async: false
  import Payments.Fixtures
  alias Payments.Refunds

  test "the list has every refund of the charge, oldest first", %{conn: conn} do
    merchant = merchant!()
    charge = charge!(merchant, "1.000", "KWD")
    other = charge!(merchant, "5.00", "USD")
    {:ok, _, _} = Refunds.create(charge.id, %{"amount" => "0.250"})
    {:ok, _, _} = Refunds.create(other.id, %{"amount" => "1.00"})
    {:ok, _, _} = Refunds.create(charge.id, %{"amount" => "0.005"})

    conn = get(conn, ~p"/api/charges/#{charge.id}/refunds")
    assert conn.status == 200, "claim violated: listing refunds returned #{conn.status}"
    body = json_response(conn, 200)

    assert Enum.map(body["refunds"], & &1["amount"]) == ["0.250", "0.005"],
           "claim violated: listed #{inspect(body)}"

    assert body["currency"] == "KWD"

    # Every refund is listed, so the list adds up to what the charge says it
    # has refunded.
    shown = conn |> recycle() |> get(~p"/api/charges/#{charge.id}") |> json_response(200)

    assert shown["refunded"] == "0.255",
           "claim violated: the list has 0.250 + 0.005 but the charge says #{shown["refunded"]}"
  end

  test "an unknown charge is a 404", %{conn: conn} do
    assert conn |> get(~p"/api/charges/999999/refunds") |> json_response(404)
  end
end
