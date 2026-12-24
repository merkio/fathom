//! Parquet export (Apache Parquet via the `parquet` crate, without Arrow), written one row group
//! at a time.
//!
//! A column's type comes from the driver's type name: integers -> INT64 (unsigned 64-bit ones as
//! UINT_64), floating point -> DOUBLE, booleans -> BOOLEAN, binary -> BYTE_ARRAY, and text,
//! decimals, dates and JSON -> UTF-8 strings. A type that is not recognised (an expression in
//! SQLite has none at all) is decided by the values of the first row group, falling back to a
//! string. A later value that does not fit its column **fails the export**: it is never
//! converted, cut or dropped. Every column is nullable, so NULLs are real nulls.

use std::io;
use std::sync::Arc;

use domain::{ResultColumn, Value};
use parquet::basic::{Compression, ConvertedType, Repetition, Type as PhysicalType};
use parquet::data_type::{BoolType, ByteArray, ByteArrayType, DoubleType, Int64Type};
use parquet::file::properties::WriterProperties;
use parquet::file::writer::{SerializedFileWriter, SerializedRowGroupWriter};
use parquet::schema::types::Type;
use ports::{ExportFormat, ResultEncoder, RowEncoder};

/// A row group is written once it has this many rows ...
const GROUP_ROWS: usize = 64 * 1024;
/// ... or its values take about this many bytes.
const GROUP_BYTES: usize = 16 * 1024 * 1024;

fn other(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Int,
    UInt,
    Double,
    Bool,
    Binary,
    /// A string column the database declares; raw bytes do not belong in it.
    Text,
    /// A string column because the values are of several kinds: each as its text.
    Mixed,
}

/// The kind a driver's type name stands for (`None`: not recognised).
fn declared(type_name: &str) -> Option<Kind> {
    let mut name = type_name.trim().to_ascii_lowercase();
    for wrapper in ["lowcardinality(", "nullable("] {
        if let Some(inner) = name.strip_prefix(wrapper).and_then(|n| n.strip_suffix(')')) {
            name = inner.to_owned();
        }
    }
    let name = name.split('(').next().unwrap_or_default().trim();
    Some(match name {
        "int" | "integer" | "tinyint" | "smallint" | "mediumint" | "bigint" | "int2" | "int4"
        | "int8" | "int16" | "int32" | "int64" | "uint8" | "uint16" | "uint32" | "year"
        | "tinyint unsigned" | "smallint unsigned" | "mediumint unsigned" | "int unsigned"
        // SQLite's name, which holds signed integers all the same.
        | "unsigned big int" => {
            Kind::Int
        }
        "uint64" | "bigint unsigned" => Kind::UInt,
        "float" | "float4" | "float8" | "float32" | "float64" | "double" | "double precision"
        | "real" => Kind::Double,
        "bool" | "boolean" => Kind::Bool,
        "bytea" | "blob" | "tinyblob" | "mediumblob" | "longblob" | "binary" | "varbinary"
        | "bit" => Kind::Binary,
        "text" | "tinytext" | "mediumtext" | "longtext" | "char" | "varchar" | "bpchar"
        | "clob" | "name" | "string" | "fixedstring" | "enum" | "set" | "numeric" | "decimal"
        | "decimal32" | "decimal64" | "decimal128" | "decimal256" | "int128" | "int256"
        | "uint128" | "uint256" | "date" | "date32" | "time" | "datetime" | "datetime64"
        | "timestamp" | "timestamptz" | "uuid" | "json" | "jsonb" => Kind::Text,
        _ => return None,
    })
}

/// Whether an integer is the same number as a double.
fn exact_double(i: i64) -> bool {
    let d = i as f64;
    // The cast back saturates, so the largest values need the extra check.
    d as i64 == i && d < i64::MAX as f64
}

/// The kind of a column whose type is not recognised, from the values seen so far.
fn inferred<'a>(values: impl Iterator<Item = &'a Value>) -> Kind {
    let mut kind: Option<Kind> = None;
    let mut inexact = false;
    for value in values {
        let next = match value {
            Value::Null => continue,
            Value::Int(i) => {
                inexact |= !exact_double(*i);
                Kind::Int
            }
            Value::Float(_) => Kind::Double,
            Value::Bool(_) => Kind::Bool,
            Value::Bytes(_) => Kind::Binary,
            _ => Kind::Mixed,
        };
        kind = Some(match (kind, next) {
            (None, k) => k,
            (Some(a), b) if a == b => a,
            (Some(Kind::Int), Kind::Double) | (Some(Kind::Double), Kind::Int) => Kind::Double,
            _ => Kind::Mixed,
        });
    }
    match kind {
        Some(Kind::Double) if inexact => Kind::Mixed,
        Some(kind) => kind,
        None => Kind::Mixed,
    }
}

fn as_int(v: &Value) -> Option<i64> {
    match v {
        Value::Int(i) => Some(*i),
        _ => None,
    }
}

/// The bits of an unsigned 64-bit value, as Parquet stores them.
fn as_uint(v: &Value) -> Option<i64> {
    match v {
        Value::Int(i) => (*i >= 0).then_some(*i),
        Value::Decimal(d) => d.parse::<u64>().ok().map(|u| u as i64),
        _ => None,
    }
}

fn as_double(v: &Value) -> Option<f64> {
    match v {
        Value::Float(f) => Some(*f),
        Value::Int(i) if exact_double(*i) => Some(*i as f64),
        _ => None,
    }
}

fn as_bool(v: &Value) -> Option<bool> {
    match v {
        Value::Bool(b) => Some(*b),
        // SQLite stores booleans as 0 and 1.
        Value::Int(0) => Some(false),
        Value::Int(1) => Some(true),
        _ => None,
    }
}

fn as_binary(v: &Value) -> Option<ByteArray> {
    match v {
        Value::Bytes(b) => Some(ByteArray::from(b.clone())),
        Value::Text(t) => Some(ByteArray::from(t.clone().into_bytes())),
        _ => None,
    }
}

fn as_text(v: &Value) -> Option<ByteArray> {
    match v {
        Value::Bytes(_) => None,
        v => Some(ByteArray::from(v.display().into_bytes())),
    }
}

fn as_mixed(v: &Value) -> Option<ByteArray> {
    Some(match v {
        Value::Bytes(b) => {
            let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
            ByteArray::from(format!("0x{hex}").into_bytes())
        }
        v => ByteArray::from(v.display().into_bytes()),
    })
}

fn what_it_is(v: &Value) -> &'static str {
    match v {
        Value::Null => "NULL",
        Value::Bool(_) => "a boolean",
        Value::Int(_) => "an integer",
        Value::Float(_) => "a floating-point number",
        Value::Decimal(_) => "a number",
        Value::Text(_) => "text",
        Value::Bytes(_) => "binary data",
        Value::Temporal(_) => "a date or time",
        Value::Json(_) => "JSON",
    }
}

/// One column of the buffered rows: the values that are not NULL, and a level per row (1: a value
/// follows, 0: NULL; the column is OPTIONAL, so one level suffices).
fn column_values<T>(
    rows: &[Vec<Value>],
    index: usize,
    convert: impl Fn(&Value) -> Option<T>,
    misfit: impl Fn(usize, &Value) -> io::Error,
) -> io::Result<(Vec<T>, Vec<i16>)> {
    let mut values = Vec::new();
    let mut levels = Vec::with_capacity(rows.len());
    for (n, row) in rows.iter().enumerate() {
        match row.get(index).filter(|v| !v.is_null()) {
            Some(v) => {
                values.push(convert(v).ok_or_else(|| misfit(n, v))?);
                levels.push(1);
            }
            None => levels.push(0),
        }
    }
    Ok((values, levels))
}

struct Writer {
    file: SerializedFileWriter<Vec<u8>>,
    kinds: Vec<Kind>,
}

/// One file: rows are collected until they make a row group.
struct Encoder {
    columns: Vec<ResultColumn>,
    buffer: Vec<Vec<Value>>,
    bytes: usize,
    /// Rows in earlier row groups.
    written: u64,
    /// Created with the first row group, when every column's kind is known.
    writer: Option<Writer>,
}

impl Encoder {
    fn open(&self) -> io::Result<Writer> {
        let kinds: Vec<Kind> = self
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                declared(&c.data_type.0)
                    .unwrap_or_else(|| inferred(self.buffer.iter().filter_map(|r| r.get(i))))
            })
            .collect();
        let mut fields = Vec::with_capacity(kinds.len());
        for (column, kind) in self.columns.iter().zip(&kinds) {
            let physical = match kind {
                Kind::Int | Kind::UInt => PhysicalType::INT64,
                Kind::Double => PhysicalType::DOUBLE,
                Kind::Bool => PhysicalType::BOOLEAN,
                Kind::Binary | Kind::Text | Kind::Mixed => PhysicalType::BYTE_ARRAY,
            };
            let mut builder = Type::primitive_type_builder(&column.name, physical)
                .with_repetition(Repetition::OPTIONAL);
            match kind {
                Kind::Text | Kind::Mixed => {
                    builder = builder.with_converted_type(ConvertedType::UTF8);
                }
                Kind::UInt => builder = builder.with_converted_type(ConvertedType::UINT_64),
                _ => {}
            }
            fields.push(Arc::new(builder.build().map_err(other)?));
        }
        let schema = Arc::new(
            Type::group_type_builder("fathom_export")
                .with_fields(fields)
                .build()
                .map_err(other)?,
        );
        let props = Arc::new(
            WriterProperties::builder()
                .set_compression(Compression::SNAPPY)
                .build(),
        );
        Ok(Writer {
            file: SerializedFileWriter::new(Vec::new(), schema, props).map_err(other)?,
            kinds,
        })
    }

    fn write_column(
        &self,
        group: &mut SerializedRowGroupWriter<'_, Vec<u8>>,
        index: usize,
        kind: Kind,
    ) -> io::Result<()> {
        let Some(mut column) = group.next_column().map_err(other)? else {
            return Ok(());
        };
        let definition = &self.columns[index];
        let misfit = |row: usize, value: &Value| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "column `{}` ({}) holds {} in row {}, which the Parquet column cannot store \
                     without changing it. Export as CSV or JSON instead.",
                    definition.name,
                    definition.data_type.0,
                    what_it_is(value),
                    self.written + row as u64 + 1
                ),
            )
        };
        let rows = &self.buffer;
        macro_rules! write {
            ($type:ty, $convert:expr) => {{
                let (values, levels) = column_values(rows, index, $convert, misfit)?;
                column
                    .typed::<$type>()
                    .write_batch(&values, Some(&levels), None)
                    .map_err(other)?;
            }};
        }
        match kind {
            Kind::Int => write!(Int64Type, as_int),
            Kind::UInt => write!(Int64Type, as_uint),
            Kind::Double => write!(DoubleType, as_double),
            Kind::Bool => write!(BoolType, as_bool),
            Kind::Binary => write!(ByteArrayType, as_binary),
            Kind::Text => write!(ByteArrayType, as_text),
            Kind::Mixed => write!(ByteArrayType, as_mixed),
        }
        column.close().map_err(other)?;
        Ok(())
    }

    fn write_group(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        let mut writer = match self.writer.take() {
            Some(writer) => writer,
            None => self.open()?,
        };
        let mut group = writer.file.next_row_group().map_err(other)?;
        for (index, kind) in writer.kinds.iter().enumerate() {
            self.write_column(&mut group, index, *kind)?;
        }
        group.close().map_err(other)?;
        // Hand over what is ready; the writer counts its own offsets, so draining is safe.
        out.append(writer.file.inner_mut());
        self.writer = Some(writer);
        self.written += self.buffer.len() as u64;
        self.buffer.clear();
        self.bytes = 0;
        Ok(())
    }
}

fn size_of(row: &[Value]) -> usize {
    row.iter()
        .map(|v| {
            std::mem::size_of::<Value>()
                + match v {
                    Value::Text(s) | Value::Decimal(s) | Value::Temporal(s) | Value::Json(s) => {
                        s.len()
                    }
                    Value::Bytes(b) => b.len(),
                    Value::Null | Value::Bool(_) | Value::Int(_) | Value::Float(_) => 0,
                }
        })
        .sum()
}

impl RowEncoder for Encoder {
    fn rows(&mut self, rows: &[Vec<Value>], out: &mut Vec<u8>) -> io::Result<()> {
        for row in rows {
            self.bytes += size_of(row);
            self.buffer.push(row.clone());
            if self.buffer.len() >= GROUP_ROWS || self.bytes >= GROUP_BYTES {
                self.write_group(out)?;
            }
        }
        Ok(())
    }

    fn finish(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        if !self.buffer.is_empty() {
            self.write_group(out)?;
        }
        let writer = match self.writer.take() {
            Some(writer) => writer,
            None => self.open()?,
        };
        out.extend(writer.file.into_inner().map_err(other)?);
        Ok(())
    }
}

/// The Parquet `ResultEncoder`; register it with `Encoders::register`.
#[derive(Debug, Default, Clone, Copy)]
pub struct ParquetEncoder;

impl ResultEncoder for ParquetEncoder {
    fn format(&self) -> ExportFormat {
        ExportFormat::Parquet
    }

    fn start(
        &self,
        columns: &[ResultColumn],
        _out: &mut Vec<u8>,
    ) -> io::Result<Box<dyn RowEncoder>> {
        Ok(Box::new(Encoder {
            columns: columns.to_vec(),
            buffer: Vec::new(),
            bytes: 0,
            written: 0,
            writer: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use bytes::Bytes;
    use domain::{DataType, ResultColumn};
    use parquet::basic::Type as Physical;
    use parquet::file::reader::{FileReader, SerializedFileReader};
    use parquet::record::Field;

    use domain::QueryResult;

    use super::*;

    fn result(columns: &[&str], rows: Vec<Vec<Value>>) -> QueryResult {
        QueryResult {
            columns: columns
                .iter()
                .map(|n| ResultColumn {
                    name: (*n).into(),
                    data_type: DataType::new("t"),
                })
                .collect(),
            rows,
            ..QueryResult::empty()
        }
    }

    fn encode(result: &QueryResult) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        let mut encoder = ParquetEncoder.start(&result.columns, &mut out)?;
        for rows in result.rows.chunks(1000) {
            encoder.rows(rows, &mut out)?;
        }
        encoder.finish(&mut out)?;
        Ok(out)
    }

    fn typed(columns: &[(&str, &str)], rows: Vec<Vec<Value>>) -> QueryResult {
        let mut r = result(&[], rows);
        r.columns = columns
            .iter()
            .map(|(n, t)| ResultColumn {
                name: (*n).into(),
                data_type: DataType::new(*t),
            })
            .collect();
        r
    }

    fn read(bytes: Vec<u8>) -> (Vec<Physical>, Vec<Vec<Field>>) {
        let reader = SerializedFileReader::new(Bytes::from(bytes)).expect("valid parquet");
        let schema = reader.metadata().file_metadata().schema_descr();
        let types = (0..schema.num_columns())
            .map(|i| schema.column(i).physical_type())
            .collect();
        let rows = reader
            .get_row_iter(None)
            .expect("rows")
            .map(|r| {
                r.expect("row")
                    .get_column_iter()
                    .map(|(_, f)| f.clone())
                    .collect()
            })
            .collect();
        (types, rows)
    }

    #[test]
    fn types_are_inferred_and_values_round_trip() {
        let r = result(
            &["id", "price", "ok", "blob", "name", "mixed"],
            vec![
                vec![
                    Value::Int(1),
                    Value::Float(1.5),
                    Value::Bool(true),
                    Value::Bytes(vec![1, 2]),
                    Value::Text("Olivia".into()),
                    Value::Int(7),
                ],
                vec![
                    Value::Int(2),
                    Value::Int(2),
                    Value::Bool(false),
                    Value::Null,
                    Value::Text("O'Brien".into()),
                    Value::Text("x".into()),
                ],
            ],
        );
        let (types, rows) = read(encode(&r).expect("render"));
        assert_eq!(
            types,
            [
                Physical::INT64,
                Physical::DOUBLE,
                Physical::BOOLEAN,
                Physical::BYTE_ARRAY,
                Physical::BYTE_ARRAY,
                Physical::BYTE_ARRAY
            ]
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0][0], Field::Long(1));
        assert_eq!(rows[0][1], Field::Double(1.5));
        assert_eq!(
            rows[1][1],
            Field::Double(2.0),
            "an int in a float column is widened"
        );
        assert_eq!(rows[0][2], Field::Bool(true));
        assert_eq!(rows[1][3], Field::Null, "NULL is a real null");
        assert_eq!(rows[1][4], Field::Str("O'Brien".into()));
        assert_eq!(
            rows[0][5],
            Field::Str("7".into()),
            "a mixed column falls back to text"
        );
    }

    #[test]
    fn exact_values_that_are_not_numbers_stay_text_and_lossless() {
        let r = result(
            &["big", "when", "doc"],
            vec![vec![
                Value::Decimal("18446744073709551615".into()),
                Value::Temporal("2026-11-27 09:42:18".into()),
                Value::Json("{\"a\":1}".into()),
            ]],
        );
        let (types, rows) = read(encode(&r).expect("render"));
        assert!(types.iter().all(|t| *t == Physical::BYTE_ARRAY));
        assert_eq!(rows[0][0], Field::Str("18446744073709551615".into()));
        assert_eq!(rows[0][1], Field::Str("2026-11-27 09:42:18".into()));
        assert_eq!(rows[0][2], Field::Str("{\"a\":1}".into()));
    }

    #[test]
    fn all_null_columns_and_empty_results_are_valid_files() {
        let r = result(&["a"], vec![vec![Value::Null], vec![Value::Null]]);
        let (types, rows) = read(encode(&r).expect("render"));
        assert_eq!(types, [Physical::BYTE_ARRAY]);
        assert_eq!(rows, vec![vec![Field::Null], vec![Field::Null]]);

        let empty = result(&["a", "b"], vec![]);
        let (_, rows) = read(encode(&empty).expect("render"));
        assert!(rows.is_empty());
    }

    #[test]
    fn column_names_with_spaces_and_quotes_are_fine() {
        let r = result(
            &["first name", "o\"dd"],
            vec![vec![Value::Int(1), Value::Int(2)]],
        );
        let bytes = encode(&r).expect("render");
        let reader = SerializedFileReader::new(Bytes::from(bytes)).expect("valid");
        let schema = reader.metadata().file_metadata().schema_descr();
        assert_eq!(schema.column(0).name(), "first name");
        assert_eq!(schema.column(1).name(), "o\"dd");
    }

    #[test]
    fn the_registered_encoder_produces_a_parquet_file() {
        let r = result(&["id"], vec![vec![Value::Int(1)]]);
        let mut encoders = ports::Encoders::new();
        encoders.register(std::sync::Arc::new(ParquetEncoder));
        let encoder = encoders.get(ExportFormat::Parquet).expect("registered");
        let mut bytes = Vec::new();
        let mut file = encoder.start(&r.columns, &mut bytes).expect("start");
        file.rows(&r.rows, &mut bytes).expect("rows");
        file.finish(&mut bytes).expect("finish");
        assert_eq!(&bytes[..4], b"PAR1", "Parquet magic number");
        assert_eq!(ExportFormat::Parquet.extension(), "parquet");
    }

    #[test]
    fn column_types_come_from_the_driver_not_from_the_values() {
        let r = typed(
            &[
                ("a", "int4"),
                ("b", "Nullable(Float64)"),
                ("c", "BOOL"),
                ("d", "bytea"),
                ("e", "DateTime64(3)"),
                ("f", "LowCardinality(Nullable(String))"),
                ("g", "bigint unsigned"),
            ],
            vec![vec![Value::Null; 7]],
        );
        let (types, _) = read(encode(&r).expect("render"));
        assert_eq!(
            types,
            [
                Physical::INT64,
                Physical::DOUBLE,
                Physical::BOOLEAN,
                Physical::BYTE_ARRAY,
                Physical::BYTE_ARRAY,
                Physical::BYTE_ARRAY,
                Physical::INT64
            ]
        );
    }

    #[test]
    fn unsigned_64_bit_values_keep_every_digit() {
        let r = typed(
            &[("n", "UInt64")],
            vec![
                vec![Value::Decimal("18446744073709551615".into())],
                vec![Value::Int(7)],
            ],
        );
        let (_, rows) = read(encode(&r).expect("render"));
        assert_eq!(rows[0][0], Field::ULong(u64::MAX));
        assert_eq!(rows[1][0], Field::ULong(7));
    }

    #[test]
    fn a_value_that_does_not_fit_its_column_fails_the_export() {
        for (ty, value) in [
            ("int8", Value::Text("abc".into())),
            ("integer", Value::Float(1.5)),
            ("int4", Value::Text("<int4>".into())),
            ("float8", Value::Int(i64::MAX)),
            ("float8", Value::Int((1 << 53) + 1)),
            ("bool", Value::Int(2)),
            ("text", Value::Bytes(vec![1])),
            ("blob", Value::Int(1)),
            ("UInt64", Value::Int(-1)),
        ] {
            let r = typed(&[("c", ty)], vec![vec![Value::Null], vec![value.clone()]]);
            let err = encode(&r).expect_err(ty);
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{ty} {value:?}");
            let message = err.to_string();
            assert!(
                message.contains("`c`") && message.contains("row 2"),
                "{message}"
            );
        }
    }

    #[test]
    fn a_large_result_is_written_in_row_groups_as_it_arrives() {
        let columns = typed(&[("n", "int8"), ("any", "any")], vec![]).columns;
        let mut out = Vec::new();
        let mut encoder = ParquetEncoder.start(&columns, &mut out).expect("start");
        let total = GROUP_ROWS * 2 + 5;
        let rows: Vec<Vec<Value>> = (0..total)
            .map(|i| vec![Value::Int(i as i64), Value::Int(i as i64)])
            .collect();
        for chunk in rows.chunks(1000) {
            encoder.rows(chunk, &mut out).expect("rows");
        }
        assert!(!out.is_empty(), "bytes are handed over before the end");
        encoder.finish(&mut out).expect("finish");
        let reader = SerializedFileReader::new(Bytes::from(out)).expect("valid");
        assert_eq!(reader.metadata().num_row_groups(), 3);
        assert_eq!(reader.metadata().file_metadata().num_rows(), total as i64);
        let last = reader
            .get_row_iter(None)
            .expect("rows")
            .last()
            .expect("a row")
            .expect("readable");
        let values: Vec<_> = last.get_column_iter().map(|(_, f)| f.clone()).collect();
        assert_eq!(
            values,
            [Field::Long(total as i64 - 1), Field::Long(total as i64 - 1)]
        );

        // A type decided by the first row group is binding for the rest.
        let mut out = Vec::new();
        let mut encoder = ParquetEncoder.start(&columns, &mut out).expect("start");
        for chunk in rows.chunks(1000) {
            encoder.rows(chunk, &mut out).expect("rows");
        }
        let late = vec![vec![Value::Int(1), Value::Text("late".into())]];
        let failed = encoder
            .rows(&late, &mut out)
            .and_then(|()| encoder.finish(&mut out));
        assert!(failed.is_err());
    }

    #[test]
    fn mixed_columns_keep_binary_values_readable() {
        let r = result(
            &["m"],
            vec![vec![Value::Int(1)], vec![Value::Bytes(vec![0xde, 0xad])]],
        );
        let (_, rows) = read(encode(&r).expect("render"));
        assert_eq!(rows[1][0], Field::Str("0xdead".into()));
    }
}
