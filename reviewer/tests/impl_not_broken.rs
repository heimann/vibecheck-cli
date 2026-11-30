//! Claim `review-leaves-impl-markers-alone` (claims.toml). Kept in its own
//! file so vibecheck can copy it onto the old code and see it fail there.

use vibecheck_reviewer::mutate::{line_mutants, Lang};

#[test]
fn impl_markers_are_not_broken_and_the_callback_still_is() {
    for line in ["  @impl true", "  @impl GenServer"] {
        let got = line_mutants(Lang::Elixir, line);
        assert!(
            got.is_empty(),
            "CLAIM-FAILED: the reviewer broke {line:?}, which no test can notice: {got:?}"
        );
    }
    let code = "  def handle_call(:count, _from, n) when n > 0, do: {:reply, n, n}";
    assert!(
        !line_mutants(Lang::Elixir, code).is_empty(),
        "CLAIM-FAILED: the reviewer made no break in the callback itself"
    );
}
