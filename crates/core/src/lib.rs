//! DuckDB scalar functions on top of [`iban_validation_rs`].
//!
//! | Function | Returns |
//! |---|---|
//! | `iban_is_valid(iban)` | `BOOLEAN` |
//! | `iban_bank_id(iban)` | `VARCHAR`, `NULL` when the IBAN is invalid or its country defines none |
//! | `iban_branch_id(iban)` | `VARCHAR`, `NULL` when the IBAN is invalid or its country defines none |
//! | `iban_parse(iban)` | `STRUCT(is_valid BOOLEAN, bank_id VARCHAR, branch_id VARCHAR)`, the three results above |
//! | `iban_format(iban)` | `VARCHAR`, the IBAN in groups of four, `NULL` when it is invalid |
//!
//! A `NULL` input gives `NULL`. By default, IBANs are expected in electronic format, without
//! spaces, with the country code in upper case, and only the countries of the SWIFT registry are
//! accepted. Every function has the same named options to change this, see [`Options`].

use std::fmt::Write as _;

use duckdb_neo::{
    AsDuckDB, DuckDBType, Error, Result,
    bind_arguments::BindArguments,
    connection::Context,
    data_chunk::VectorCollection,
    enums::FunctionProperty,
    extension::Extension,
    scalar::{ScalarBindCallbacks, ScalarCallbacks, ScalarFunctionBuilder},
    signature::{
        FunctionDocumentationBuilder, FunctionParameter, FunctionParameterKind, SignatureBuilder,
    },
    vector::{RowWriter as _, Unknown, Vector},
};
use iban_validation_rs::{
    CountrySet, Iban, OwnedIban, Separators, validate_iban_str_print_with_separators,
    validate_iban_str_with,
};

const CATEGORY: &str = "iban";

const PRINT_FORMAT: &str = "print_format";
const ALLOW_DASHES: &str = "allow_dashes";
const ALLOW_NON_REGISTRY: &str = "allow_non_registry";

/// What a call accepts. Read once per call site, not for each row.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Options {
    /// Separators to ignore, `None` for the electronic format only: `print_format := true` ignores
    /// spaces, `allow_dashes := true` spaces and dashes.
    separators: Option<Separators>,
    /// `allow_non_registry := true` adds the countries that are not in the SWIFT registry.
    countries: CountrySet,
}

impl Options {
    fn bind(arguments: &BindArguments<'_>) -> Result<Self> {
        let option = |name: &str| -> Result<bool> {
            let Some(argument) = arguments.arg_by_name(name)? else {
                return Ok(false);
            };
            // Not a column. DuckDB gives NULL for a NULL option, without calling the function.
            argument.resolved_value::<bool>()?.flatten().ok_or_else(|| {
                Error::invalid_input(format!("{name} must be a constant, true or false"))
            })
        };
        let separators = match (option(PRINT_FORMAT)?, option(ALLOW_DASHES)?) {
            (_, true) => Some(Separators::SpacesAndDashes),
            (true, false) => Some(Separators::Spaces),
            (false, false) => None,
        };
        Ok(Options {
            separators,
            countries: option(ALLOW_NON_REGISTRY)?.into(),
        })
    }

    fn is_valid(self, text: &str) -> bool {
        match self.separators {
            None => validate_iban_str_with(text, self.countries).is_ok(),
            Some(separators) => {
                validate_iban_str_print_with_separators(text, self.countries, separators).is_ok()
            }
        }
    }

    /// Validates the text and gives the IBAN to `read`, `None` when it is invalid. An `Iban`
    /// borrows its text, which must be copied first when there are separators to remove.
    fn with_iban<R>(self, text: &str, read: impl FnOnce(Option<Iban<'_>>) -> R) -> R {
        match self.separators {
            None => read(Iban::new_with(text, self.countries).ok()),
            Some(separators) => {
                let iban =
                    OwnedIban::from_print_with_separators(text, self.countries, separators).ok();
                read(iban.as_ref().map(OwnedIban::as_iban))
            }
        }
    }
}

/// Reads the options of a function when a query is bound.
macro_rules! bind_options {
    ($($function:ty),*) => {$(
        impl ScalarBindCallbacks for $function {
            fn bind(&self, _context: &Context, arguments: BindArguments<'_>) -> Result<Options> {
                Options::bind(&arguments)
            }
        }
    )*};
}

bind_options!(IsValid, Identifier, Parse, Format);

/// `iban_is_valid(iban)`
struct IsValid;

impl ScalarCallbacks for IsValid {
    type BindData = Options;
    type InitData = ();

    fn exec(
        &self,
        _context: &Context,
        options: Option<&Self::BindData>,
        _init_data: Option<&mut Self::InitData>,
        vectors: &mut VectorCollection,
        output: Vector<'_, Unknown>,
    ) -> Result<()> {
        let options = options.copied().unwrap_or_default();
        let mut output = output.cast::<bool>()?;
        output.set_size(vectors.row_count()?)?;
        let input = vectors.get_vector_at::<String>(0)?;
        let reader = input.reader()?;
        let mut writer = output.writer()?;
        for (row, value) in reader.iter().enumerate() {
            match value {
                Some(iban) => writer.set(row, &options.is_valid(iban))?,
                None => writer.set_null(row)?,
            }
        }
        Ok(())
    }
}

/// `iban_bank_id(iban)` and `iban_branch_id(iban)`: one identifier of a valid IBAN.
struct Identifier(for<'a> fn(&Iban<'a>) -> Option<&'a str>);

impl ScalarCallbacks for Identifier {
    type BindData = Options;
    type InitData = ();

    fn exec(
        &self,
        _context: &Context,
        options: Option<&Self::BindData>,
        _init_data: Option<&mut Self::InitData>,
        vectors: &mut VectorCollection,
        output: Vector<'_, Unknown>,
    ) -> Result<()> {
        let options = options.copied().unwrap_or_default();
        let mut output = output.cast::<String>()?;
        output.set_size(vectors.row_count()?)?;
        let input = vectors.get_vector_at::<String>(0)?;
        let reader = input.reader()?;
        let mut writer = output.writer()?;
        for (row, value) in reader.iter().enumerate() {
            let Some(value) = value else {
                writer.set_null(row)?;
                continue;
            };
            options.with_iban(value, |iban| match iban.and_then(|iban| (self.0)(&iban)) {
                Some(id) => writer.set(row, id),
                None => writer.set_null(row),
            })?;
        }
        Ok(())
    }
}

/// `iban_format(iban)`: a valid IBAN in print format, in groups of four separated by spaces.
struct Format;

impl ScalarCallbacks for Format {
    type BindData = Options;
    type InitData = ();

    fn exec(
        &self,
        _context: &Context,
        options: Option<&Self::BindData>,
        _init_data: Option<&mut Self::InitData>,
        vectors: &mut VectorCollection,
        output: Vector<'_, Unknown>,
    ) -> Result<()> {
        let options = options.copied().unwrap_or_default();
        let mut output = output.cast::<String>()?;
        output.set_size(vectors.row_count()?)?;
        let input = vectors.get_vector_at::<String>(0)?;
        let reader = input.reader()?;
        let mut writer = output.writer()?;
        // Reused for every row, to allocate once.
        let mut print = String::new();
        for (row, value) in reader.iter().enumerate() {
            print.clear();
            if let Some(value) = value {
                options.with_iban(value, |iban| {
                    if let Some(iban) = iban {
                        write!(print, "{:#}", OwnedIban::from(iban))
                            .expect("writing to a String cannot fail");
                    }
                });
            }
            match print.as_str() {
                "" => writer.set_null(row)?,
                print => writer.set(row, print)?,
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
    type BindData = Options;
    type InitData = ();

    fn exec(
        &self,
        _context: &Context,
        options: Option<&Self::BindData>,
        _init_data: Option<&mut Self::InitData>,
        vectors: &mut VectorCollection,
        output: Vector<'_, Unknown>,
    ) -> Result<()> {
        let options = options.copied().unwrap_or_default();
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
            options.with_iban(value, |iban| -> Result<()> {
                writer.is_valid.set(row, &iban.is_some())?;
                writer
                    .bank_id
                    .set_option(row, iban.as_ref().and_then(|iban| iban.bank_id()))?;
                writer
                    .branch_id
                    .set_option(row, iban.as_ref().and_then(|iban| iban.branch_id()))
            })?;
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
    let option =
        |name| FunctionParameter::with_default(name, false).kind(FunctionParameterKind::Named);
    Ok(SignatureBuilder::new()
        .param(FunctionParameter::new::<String>("iban"))
        .param(option(PRINT_FORMAT))
        .param(option(ALLOW_DASHES))
        .param(option(ALLOW_NON_REGISTRY))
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
    .with_bind()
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
    .with_bind()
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
    .with_bind()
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
    .with_bind()
    .set_property(FunctionProperty::IsFallible(false))
    .register(extension)?;

    ScalarFunctionBuilder::new(
        "iban_format",
        signature::<String>(
            extension,
            "A valid IBAN in print format, in groups of four separated by spaces, NULL when the IBAN is invalid.",
            (
                "Format an IBAN",
                "SELECT iban_format('DE44500105175407324931')",
            ),
        )?,
        Format,
    )
    .with_bind()
    .set_property(FunctionProperty::IsFallible(false))
    .register(extension)
}
