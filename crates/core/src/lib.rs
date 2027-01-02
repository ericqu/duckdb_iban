//! DuckDB scalar functions on top of [`iban_validation_rs`].
//!
//! | Function | Returns |
//! |---|---|
//! | `iban_is_valid(iban)` | `BOOLEAN` |
//! | `iban_bank_id(iban)` | `VARCHAR`, `NULL` when the IBAN is invalid or its country defines none |
//! | `iban_branch_id(iban)` | `VARCHAR`, `NULL` when the IBAN is invalid or its country defines none |
//! | `iban_parse(iban)` | `STRUCT(is_valid BOOLEAN, bank_id VARCHAR, branch_id VARCHAR)`, the three results above |
//!
//! A `NULL` input gives `NULL`. IBANs are expected in electronic format, without spaces,
//! and with the country code in upper case.

use duckdb_neo::{
    AsDuckDB, DuckDBType, Result,
    connection::Context,
    data_chunk::VectorCollection,
    enums::FunctionProperty,
    extension::Extension,
    scalar::{ScalarCallbacks, ScalarFunctionBuilder},
    signature::{FunctionDocumentationBuilder, FunctionParameter, SignatureBuilder},
    vector::{RowWriter as _, Unknown, Vector},
};
use iban_validation_rs::{Iban, validate_iban_str};

const CATEGORY: &str = "iban";

/// `iban_is_valid(iban)`
struct IsValid;

impl ScalarCallbacks for IsValid {
    type BindData = ();
    type InitData = ();

    fn exec(
        &self,
        _context: &Context,
        _bind_data: Option<&Self::BindData>,
        _init_data: Option<&mut Self::InitData>,
        vectors: &mut VectorCollection,
        output: Vector<'_, Unknown>,
    ) -> Result<()> {
        let mut output = output.cast::<bool>()?;
        output.set_size(vectors.row_count()?)?;
        let input = vectors.get_vector_at::<String>(0)?;
        let reader = input.reader()?;
        let mut writer = output.writer()?;
        for (row, value) in reader.iter().enumerate() {
            match value {
                Some(iban) => writer.set(row, &validate_iban_str(iban).is_ok())?,
                None => writer.set_null(row)?,
            }
        }
        Ok(())
    }
}

/// `iban_bank_id(iban)` and `iban_branch_id(iban)`: one identifier of a valid IBAN.
struct Identifier(for<'a> fn(&Iban<'a>) -> Option<&'a str>);

impl ScalarCallbacks for Identifier {
    type BindData = ();
    type InitData = ();

    fn exec(
        &self,
        _context: &Context,
        _bind_data: Option<&Self::BindData>,
        _init_data: Option<&mut Self::InitData>,
        vectors: &mut VectorCollection,
        output: Vector<'_, Unknown>,
    ) -> Result<()> {
        let mut output = output.cast::<String>()?;
        output.set_size(vectors.row_count()?)?;
        let input = vectors.get_vector_at::<String>(0)?;
        let reader = input.reader()?;
        let mut writer = output.writer()?;
        for (row, value) in reader.iter().enumerate() {
            let id = value
                .and_then(|iban| Iban::new(iban).ok())
                .and_then(|iban| (self.0)(&iban));
            match id {
                Some(id) => writer.set(row, id)?,
                None => writer.set_null(row)?,
            }
        }
        Ok(())
    }
}

/// The result of `iban_parse(iban)`.
#[derive(AsDuckDB)]
#[duckdb(writer)]
struct Parsed {
    is_valid: bool,
    bank_id: Option<String>,
    branch_id: Option<String>,
}

/// `iban_parse(iban)`: validity and both identifiers.
///
/// The IBAN is validated once, where calling the three other functions validates it three times.
/// An invalid IBAN gives a struct with `is_valid` false, a `NULL` input a `NULL` struct.
struct Parse;

impl ScalarCallbacks for Parse {
    type BindData = ();
    type InitData = ();

    fn exec(
        &self,
        _context: &Context,
        _bind_data: Option<&Self::BindData>,
        _init_data: Option<&mut Self::InitData>,
        vectors: &mut VectorCollection,
        output: Vector<'_, Unknown>,
    ) -> Result<()> {
        let mut output = output.cast::<Parsed>()?;
        output.set_size(vectors.row_count()?)?;
        let input = vectors.get_vector_at::<String>(0)?;
        let reader = input.reader()?;
        let mut writer = output.row_writer()?;
        for (row, value) in reader.iter().enumerate() {
            let Some(value) = value else {
                writer.set_null(row)?;
                continue;
            };
            let iban = Iban::new(value).ok();
            writer.is_valid.set(row, &iban.is_some())?;
            writer
                .bank_id
                .set_option(row, iban.as_ref().and_then(|iban| iban.bank_id()))?;
            writer
                .branch_id
                .set_option(row, iban.as_ref().and_then(|iban| iban.branch_id()))?;
            writer.set_valid(row)?;
        }
        Ok(())
    }
}

fn signature<R: DuckDBType>(
    extension: &Extension,
    description: &str,
    example: (&str, &str),
) -> Result<SignatureBuilder> {
    Ok(SignatureBuilder::new()
        .param(FunctionParameter::new::<String>("iban"))
        .return_type(R::logical_type(extension)?)
        .documentation(
            FunctionDocumentationBuilder::new()
                .description(description)
                .add_example(example.0, example.1)
                .add_category(CATEGORY),
        ))
}

/// Register the functions.
///
/// They are declared infallible: any text gives a result or `NULL`, never an error. This lets
/// DuckDB evaluate each distinct value of a repeated column once and move filters around freely.
pub fn register(extension: &Extension) -> Result<()> {
    ScalarFunctionBuilder::new(
        "iban_is_valid",
        signature::<bool>(
            extension,
            "Whether the text is a valid IBAN: country, length, structure and check digits, from the SWIFT IBAN registry.",
            (
                "Validate an IBAN",
                "SELECT iban_is_valid('DE44500105175407324931')",
            ),
        )?,
        IsValid,
    )
    .set_property(FunctionProperty::IsFallible(false))
    .register(extension)?;

    ScalarFunctionBuilder::new(
        "iban_parse",
        signature::<Parsed>(
            extension,
            "Validity, bank identifier and branch identifier of an IBAN in a struct, faster than calling the three functions.",
            (
                "Parse an IBAN",
                "SELECT iban_parse('GB29NWBK60161331926819')",
            ),
        )?,
        Parse,
    )
    .set_property(FunctionProperty::IsFallible(false))
    .register(extension)?;

    ScalarFunctionBuilder::new(
        "iban_bank_id",
        signature::<String>(
            extension,
            "Bank identifier of a valid IBAN, NULL when the IBAN is invalid or its country defines none.",
            (
                "Bank of an IBAN",
                "SELECT iban_bank_id('GB29NWBK60161331926819')",
            ),
        )?,
        Identifier(|iban| iban.bank_id()),
    )
    .set_property(FunctionProperty::IsFallible(false))
    .register(extension)?;

    ScalarFunctionBuilder::new(
        "iban_branch_id",
        signature::<String>(
            extension,
            "Branch identifier of a valid IBAN, NULL when the IBAN is invalid or its country defines none.",
            (
                "Branch of an IBAN",
                "SELECT iban_branch_id('GB29NWBK60161331926819')",
            ),
        )?,
        Identifier(|iban| iban.branch_id()),
    )
    .set_property(FunctionProperty::IsFallible(false))
    .register(extension)
}
