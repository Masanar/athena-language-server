defmodule Fixture.Token do
  def lt?({:tok, m}, {:tok, n}), do: m < n
end
