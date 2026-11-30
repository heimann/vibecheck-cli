//! Claim `review-leaves-doc-text-alone` (claims.toml). Kept in its own file
//! so vibecheck can copy it onto the old code and see it fail there.
#![allow(clippy::unwrap_used)]

use vibecheck_reviewer::diff::{AddedLine, ChangedFile};
use vibecheck_reviewer::mutate::candidates;

const CHARGES: &str = r#"defmodule Payments.Charges do
  @moduledoc """
  A retry with the same key and the same amount gets the first charge.
  A different amount or currency is refused.
  """

  @doc """
  Charges once per key; `amount > 0` and the currency must match.
  """
  def charge(amount, currency) when amount > 0 and currency == "EUR" do
    {:ok, amount}
  end

  @query """
  SELECT id FROM charges WHERE amount > 0 AND key = $1
  """
end
"#;

#[test]
fn breaks_skip_documentation_heredocs_and_only_them() {
    let file = ChangedFile {
        path: "lib/payments/charges.ex".into(),
        added: CHARGES
            .lines()
            .enumerate()
            .map(|(i, text)| AddedLine {
                number: u32::try_from(i + 1).unwrap(),
                text: text.to_string(),
            })
            .collect(),
        ..ChangedFile::default()
    };
    let found = candidates(&[file], &|_| Some(CHARGES.to_string()));
    let lines: Vec<u32> = found.mutants.iter().map(|m| m.line).collect();
    // Lines 3, 4 and 8 are documentation text; 7 and 2 open the heredocs.
    for doc in [3, 4, 8] {
        assert!(
            !lines.contains(&doc),
            "CLAIM-FAILED: the reviewer broke documentation text on line {doc}: {:?}",
            found
                .mutants
                .iter()
                .filter(|m| m.line == doc)
                .collect::<Vec<_>>()
        );
    }
    // The code is still broken, and so is a heredoc that is not documentation.
    for code in [10, 15] {
        assert!(
            lines.contains(&code),
            "CLAIM-FAILED: the reviewer made no break on line {code}: {lines:?}"
        );
    }
}
