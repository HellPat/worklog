# Reviewed equivalent mutations

Mutation reports retain failures and timeouts. A mutation is excluded only when
its behavior is identical for every input, with the reason recorded here.

## Reader connection flags: OR to XOR

`Reader::open` combines `SQLITE_OPEN_READ_ONLY` and `SQLITE_OPEN_NO_MUTEX`.
The bundled SQLite bindings define those bits as `1` and `32768`. They have no
overlapping bits, so both OR and XOR always produce `32769`. Replacing this one
operator cannot change connection behavior, and no behavioral test can kill it.

The reader campaign excludes only the mutation named
`replace | with ^ in Reader::open`. Revisit this exclusion if the flag expression
changes. Other operator mutations remain enabled. The raw survivor is retained in
the ignored evidence reports for review.
