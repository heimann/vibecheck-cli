defmodule PaymentsWeb.AuditController do
  use PaymentsWeb, :controller

  def show(conn, _params) do
    %{rows: rows, violations: violations} = Payments.Audit.run()
    json(conn, %{rows: rows, violations: Enum.map(violations, &inspect/1)})
  end
end
