defmodule Payments.IdempotencyKey do
  @moduledoc "An idempotency key is optional; when given, it is 1 to 255 bytes."

  @key_max 255

  def check(nil), do: :ok

  def check(key) when is_binary(key) and byte_size(key) in 1..@key_max, do: :ok

  def check(_), do: {:error, :invalid_idempotency_key}
end
