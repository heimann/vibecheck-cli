defmodule PaymentsWeb.Router do
  use PaymentsWeb, :router

  pipeline :api do
    plug :accepts, ["json"]
  end

  scope "/api", PaymentsWeb do
    pipe_through :api

    post "/merchants", MerchantController, :create
    get "/merchants/:id/balances", MerchantController, :balances
    get "/charges/:id", MerchantController, :show_charge
    post "/merchants/:merchant_id/charges", ChargeController, :create
    post "/charges/:charge_id/refunds", RefundController, :create
    get "/charges/:charge_id/refunds", RefundListController, :index
    get "/audit", AuditController, :show
  end
end
