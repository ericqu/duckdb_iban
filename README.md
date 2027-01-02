# iban: IBAN validation for DuckDB

Validate IBANs and extract their bank and branch identifiers in SQL. Country, length, structure
and check digits are verified against the official SWIFT IBAN registry, using the
[iban_validation_rs](https://github.com/ericqu/iban_validation) Rust crate.

```sql
SELECT iban_is_valid('GB29NWBK60161331926819'),   -- true
       iban_bank_id('GB29NWBK60161331926819'),    -- NWBK
       iban_branch_id('GB29NWBK60161331926819');  -- 601613

-- Rows to fix
SELECT * FROM payments WHERE NOT iban_is_valid(iban);
```

| Function | Returns |
| --- | --- |
| `iban_is_valid(VARCHAR)` | `BOOLEAN` |
| `iban_bank_id(VARCHAR)` | `VARCHAR`, `NULL` when the IBAN is invalid or its country defines no bank identifier |
| `iban_branch_id(VARCHAR)` | `VARCHAR`, `NULL` when the IBAN is invalid or its country defines no branch identifier |
| `iban_parse(VARCHAR)` | `STRUCT(is_valid BOOLEAN, bank_id VARCHAR, branch_id VARCHAR)`, the three results above |
| `iban_format(VARCHAR)` | `VARCHAR`, the IBAN in groups of four to show it to a person, `NULL` when it is invalid |

A `NULL` input gives `NULL`.

To get several of these values, use `iban_parse`: it validates each IBAN once, where the separate
functions each validate it again.

```sql
SELECT iban, p.is_valid, p.bank_id, p.branch_id
FROM (SELECT iban, iban_parse(iban) AS p FROM payments);
```

By default, IBANs must be in electronic format, without spaces, and only the countries of the SWIFT
registry are accepted. Every function has the same options to accept more:

| Option | Effect |
| --- | --- |
| `print_format := true` | Ignores spaces |
| `allow_dashes := true` | Ignores dashes and spaces |
| `allow_non_registry := true` | Also accepts 22 countries whose account numbers have the shape of an IBAN but are not in the registry, such as Morocco (community-sourced, weaker guarantees) |

```sql
SELECT iban_is_valid('DE44 5001 0517 5407 3249 31', print_format := true),           -- true
       iban_bank_id('DE44-5001-0517-5407-3249-31', allow_dashes := true),            -- 50010517
       iban_format('MA64011519000001205000534921', allow_non_registry := true);      -- MA64 0115 1900 0001 2050 0053 4921
```

The value of an option must be a constant, not a column.

Upper and lower case are different: the country code must be in upper case, and lower case letters
are valid only where the registry allows them for the country.

A valid IBAN is well formed; this does not tell whether the account exists. National check digits
inside the account number are not verified.

## Building

Needs Rust, Python 3 with venv, Make and Git.

```sh
git clone --recurse-submodules https://github.com/ericqu/duckdb_iban
cd duckdb_iban
make configure
make release
make test_release
duckdb -unsigned -cmd "LOAD '$PWD/build/release/iban.duckdb_extension';"
```

### In the browser

The extension also runs in DuckDB-Wasm. This needs [Emscripten](https://emscripten.org/) and
`rustup target add wasm32-unknown-emscripten`:

```sh
make wasm_eh
python3 scripts/host_wasm_target.py
```

Then follow the printed instructions to load it in <https://shell.duckdb.org>. Your data stays in
the browser.

### DuckDB versions

The extension loads only in the DuckDB version it was built for. To move to another version, change
`TARGET_DUCKDB_VERSION` in the Makefile, `duckdb-neo` in `Cargo.toml`, `api_version` in
`crates/native/src/lib.rs` and `crates/wasm/src/lib.rs`, and `duckdb_version` in
`.github/workflows/MainDistributionPipeline.yml`. CI also runs the tests in development builds of
DuckDB, as an early warning.

The build reads the extension version from git, so the repository needs at least one commit;
otherwise pass one, e.g. `make configure EXTENSION_VERSION=dev`.

## License

MIT
