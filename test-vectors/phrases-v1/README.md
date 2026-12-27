# `phrases-v1` test vectors

These samples use an invented parcel desk. They show the causes contract's text
and list wire forms, not the shape required by any particular card contract.

- `texts.json`: a phrase, `as_written`, and a joined row containing another join
  and a `written` part. The inner join uses an unknown word that survives reading.
- `words.json`: all the displayed text for a card with a title, a prompt, two
  facts and two options. The English wording would be carried separately by the card.
- `list.json`: the parcel desk's canonical list with a cause and the phrases used
  by the card.
- `refused-texts.json`: named examples that cannot be read, with the reason for each.
- `refused-lists.json`: named invalid list examples, with their `ListError::kind()`.
- `SHA256SUMS`: checksums of the sample files and this README.
