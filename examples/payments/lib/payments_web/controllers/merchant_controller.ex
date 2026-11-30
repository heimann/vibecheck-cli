defmodule PaymentsWeb.MerchantController do
  use PaymentsWeb, :controller
  alias Payments.{Charges, Ledger, Merchant, Money, Repo}
  alias PaymentsWeb.{ApiErrors, ChargeJSON}

  def create(conn, %{"name" => name}) when is_binary(name) and name != "" do
    merchant = Repo.insert!(%Merchant{name: name})
    conn |> put_status(201) |> json(%{id: merchant.id, name: merchant.name})
  end

  def create(conn, _params), do: ApiErrors.send_error(conn, :invalid_name)

  def balances(conn, %{"id" => id}) do
    balances =
      for currency <- Money.currencies(), into: %{} do
        {currency, Money.format(Ledger.balance(id, currency), currency)}
      end

    json(conn, %{merchant_id: String.to_integer(id), balances: balances})
  end

  def show_charge(conn, %{"id" => id}) do
    case Charges.get(id) do
      nil -> ApiErrors.send_error(conn, :charge_not_found)
      charge -> json(conn, ChargeJSON.render(charge))
    end
  end
end
