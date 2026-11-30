defmodule Payments.Refunds do
  @moduledoc """
  Partial refunds. A charge can be refunded in several parts, in its own
  currency, until the parts add up to the charge's amount.
  """

  def list(_charge_id) do
    raise "regenerate from the claims"
  end

  @doc "Returns `{:ok, refund, charge}` or `{:error, reason}`."
  def create(_charge_id, _params) do
    raise "regenerate from the claims"
  end
end
