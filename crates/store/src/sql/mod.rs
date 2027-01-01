//! L'accès à la base : l'API de rusqlite (`Connection`, `Statement`, `Row`, `params!`…), servie
//! par SQLite ou par PostgreSQL.
//!
//! Le store est écrit contre ce module comme il l'était contre rusqlite. Avec SQLite, chaque appel
//! est transmis tel quel. Avec PostgreSQL (haute disponibilité), la requête est traduite
//! ([`translate`]), ses paramètres liés en littéraux, et elle part par le protocole simple : toutes
//! les valeurs reviennent en texte et sont converties vers le type demandé, à la manière du typage
//! souple de SQLite. Les erreurs PostgreSQL sont rendues sous forme d'erreurs rusqlite (une
//! violation de contrainte reste une `ConstraintViolation`), pour que le code qui les distingue
//! n'ait pas à connaître la base.

pub(crate) mod pg;
pub(crate) mod translate;

pub use rusqlite::{
    ffi, types, Error, ErrorCode, OpenFlags, OptionalExtension, Result, TransactionBehavior,
};

use rusqlite::types::{Value, ValueRef};
use std::ops::{Deref, DerefMut};

/// Une connexion, à SQLite ou à PostgreSQL.
pub enum Connection {
    Lite(rusqlite::Connection),
    Pg(pg::PgConn),
}

impl Connection {
    /// See [`pg::PgConn::reopen_if_closed`]; nothing to do for SQLite.
    pub(crate) fn reopen_if_closed(&mut self) {
        if let Connection::Pg(c) = self {
            c.reopen_if_closed();
        }
    }
}

impl From<rusqlite::Connection> for Connection {
    fn from(c: rusqlite::Connection) -> Self {
        Connection::Lite(c)
    }
}

fn values<P: Params>(p: P) -> Result<Vec<Value>> {
    p.into_values()
}

impl Connection {
    /// Une base SQLite en mémoire (tests).
    pub fn open_in_memory() -> Result<Connection> {
        let c = rusqlite::Connection::open_in_memory()?;
        crate::fold::register(&c)?;
        Ok(Connection::Lite(c))
    }

    /// La base est-elle PostgreSQL ?
    pub fn is_postgres(&self) -> bool {
        matches!(self, Connection::Pg(_))
    }

    /// La connexion SQLite, pour le code propre à SQLite (PRAGMA, sauvegarde) ; `None` sous
    /// PostgreSQL.
    pub fn sqlite(&self) -> Option<&rusqlite::Connection> {
        match self {
            Connection::Lite(c) => Some(c),
            Connection::Pg(_) => None,
        }
    }

    pub fn execute<P: Params>(&self, sql: &str, p: P) -> Result<usize> {
        match self {
            Connection::Lite(c) => c.execute(sql, rusqlite::params_from_iter(values(p)?)),
            Connection::Pg(c) => c.execute(sql, &values(p)?),
        }
    }

    pub fn execute_batch(&self, sql: &str) -> Result<()> {
        match self {
            Connection::Lite(c) => c.execute_batch(sql),
            Connection::Pg(c) => c.batch(sql),
        }
    }

    pub fn query_row<T, P, F>(&self, sql: &str, p: P, f: F) -> Result<T>
    where
        P: Params,
        F: FnOnce(&Row<'_>) -> Result<T>,
    {
        match self {
            Connection::Lite(c) => c.query_row(sql, rusqlite::params_from_iter(values(p)?), |r| {
                f(&Row::Lite(r))
            }),
            Connection::Pg(c) => {
                let rows = c.query(sql, &values(p)?)?;
                match rows.first() {
                    Some(r) => f(&Row::Pg(r)),
                    None => Err(Error::QueryReturnedNoRows),
                }
            }
        }
    }

    pub fn prepare(&self, sql: &str) -> Result<Statement<'_>> {
        match self {
            Connection::Lite(c) => Ok(Statement::Lite(c.prepare(sql)?)),
            Connection::Pg(c) => Ok(Statement::Pg {
                conn: c,
                sql: sql.to_owned(),
            }),
        }
    }

    pub fn prepare_cached(&self, sql: &str) -> Result<Statement<'_>> {
        match self {
            Connection::Lite(c) => Ok(Statement::LiteCached(c.prepare_cached(sql)?)),
            Connection::Pg(c) => Ok(Statement::Pg {
                conn: c,
                sql: sql.to_owned(),
            }),
        }
    }

    pub fn transaction(&mut self) -> Result<Transaction<'_>> {
        self.transaction_with_behavior(TransactionBehavior::Deferred)
    }

    pub fn transaction_with_behavior(&mut self, b: TransactionBehavior) -> Result<Transaction<'_>> {
        let begin = match (&*self, b) {
            (Connection::Pg(_), _) => "BEGIN",
            (Connection::Lite(_), TransactionBehavior::Immediate) => "BEGIN IMMEDIATE",
            (Connection::Lite(_), TransactionBehavior::Exclusive) => "BEGIN EXCLUSIVE",
            (Connection::Lite(_), _) => "BEGIN DEFERRED",
        };
        self.execute_batch(begin)?;
        if let Connection::Pg(c) = &*self {
            // SQLite serializes write transactions across processes (the CLI and the server share
            // the file). PostgreSQL in READ COMMITTED would not: the same global lock, held until
            // COMMIT/ROLLBACK, keeps the transactions of every process one after the other.
            if let Err(e) = c.native(&format!("SELECT pg_advisory_xact_lock({})", pg::WRITE_LOCK)) {
                let _ = c.native("ROLLBACK");
                return Err(e);
            }
        }
        Ok(Transaction {
            conn: self,
            done: false,
        })
    }

    /// L'identifiant de la dernière ligne insérée (sous PostgreSQL : `lastval()`, la dernière
    /// valeur tirée d'une séquence par cette connexion).
    pub fn last_insert_rowid(&self) -> i64 {
        match self {
            Connection::Lite(c) => c.last_insert_rowid(),
            Connection::Pg(c) => c.lastval(),
        }
    }

    /// Chaque ligne en objet JSON `{colonne: valeur}` (les octets deviennent `null`). Sous
    /// PostgreSQL, `row_to_json` garde les types (le protocole simple, lui, rend du texte).
    pub fn query_json_objects<P: Params>(&self, sql: &str, p: P) -> Result<Vec<serde_json::Value>> {
        use serde_json::{json, Value as J};
        match self {
            Connection::Lite(c) => {
                let mut s = c.prepare(sql)?;
                let names: Vec<String> = s.column_names().map(str::to_owned).collect();
                let it = s.query_map(rusqlite::params_from_iter(values(p)?), |r| {
                    let mut m = serde_json::Map::new();
                    for (i, name) in names.iter().enumerate() {
                        let v = match r.get_ref(i)? {
                            ValueRef::Null | ValueRef::Blob(_) => J::Null,
                            ValueRef::Integer(x) => json!(x),
                            ValueRef::Real(x) => json!(x),
                            ValueRef::Text(t) => json!(String::from_utf8_lossy(t)),
                        };
                        m.insert(name.clone(), v);
                    }
                    Ok(J::Object(m))
                })?;
                it.collect()
            }
            Connection::Pg(c) => {
                let wrapped = format!("SELECT row_to_json(q)::text FROM ({sql}) q");
                c.query(&wrapped, &values(p)?)?
                    .iter()
                    .map(|r| {
                        let text = r.value(0).unwrap_or("null");
                        let mut v: J = serde_json::from_str(text).map_err(|e| {
                            Error::FromSqlConversionFailure(0, types::Type::Text, Box::new(e))
                        })?;
                        if let J::Object(m) = &mut v {
                            for x in m.values_mut() {
                                if x.as_str().is_some_and(|s| s.starts_with("\\x")) {
                                    *x = J::Null;
                                }
                            }
                        }
                        Ok(v)
                    })
                    .collect()
            }
        }
    }

    fn lite_only(&self, what: &str) -> Result<&rusqlite::Connection> {
        self.sqlite().ok_or_else(|| pg::unsupported(what))
    }

    pub fn pragma_query_value<T, F>(&self, schema: Option<&str>, name: &str, f: F) -> Result<T>
    where
        F: FnOnce(&rusqlite::Row<'_>) -> Result<T>,
    {
        self.lite_only("PRAGMA")?
            .pragma_query_value(schema, name, f)
    }

    pub fn pragma_update<V: ToSql>(&self, schema: Option<&str>, name: &str, v: V) -> Result<()> {
        self.lite_only("PRAGMA")?
            .pragma_update(schema, name, v.to_value())
    }
}

/// Une transaction ; annulée si elle n'est pas validée avant d'être abandonnée.
pub struct Transaction<'c> {
    conn: &'c mut Connection,
    done: bool,
}

impl Transaction<'_> {
    pub fn commit(mut self) -> Result<()> {
        self.done = true;
        self.conn.execute_batch("COMMIT")
    }

    pub fn rollback(mut self) -> Result<()> {
        self.done = true;
        self.conn.execute_batch("ROLLBACK")
    }
}

impl Deref for Transaction<'_> {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn
    }
}

impl DerefMut for Transaction<'_> {
    fn deref_mut(&mut self) -> &mut Connection {
        self.conn
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if !self.done {
            let _ = self.conn.execute_batch("ROLLBACK");
        }
    }
}

/// Une requête préparée (sous PostgreSQL : son texte, exécuté à chaque appel).
pub enum Statement<'c> {
    Lite(rusqlite::Statement<'c>),
    LiteCached(rusqlite::CachedStatement<'c>),
    Pg { conn: &'c pg::PgConn, sql: String },
}

/// Les lignes d'une requête, déjà converties par la fonction de `query_map`.
pub type MappedRows<'s, T> = Box<dyn Iterator<Item = Result<T>> + 's>;

impl<'c> Statement<'c> {
    fn lite(&mut self) -> Option<&mut rusqlite::Statement<'c>> {
        match self {
            Statement::Lite(s) => Some(s),
            Statement::LiteCached(s) => Some(s),
            Statement::Pg { .. } => None,
        }
    }

    pub fn query_map<T, P, F>(&mut self, p: P, mut f: F) -> Result<MappedRows<'_, T>>
    where
        P: Params,
        F: FnMut(&Row<'_>) -> Result<T> + 'c,
        T: 'c,
    {
        let v = values(p)?;
        if let Statement::Pg { conn, sql } = self {
            let rows = conn.query(sql, &v)?;
            let out: Vec<Result<T>> = rows.iter().map(|r| f(&Row::Pg(r))).collect();
            return Ok(Box::new(out.into_iter()));
        }
        let s = self.lite().expect("sqlite statement");
        Ok(Box::new(
            s.query_map(rusqlite::params_from_iter(v), move |r| f(&Row::Lite(r)))?,
        ))
    }

    pub fn query<P: Params>(&mut self, p: P) -> Result<Rows<'_>> {
        let v = values(p)?;
        if let Statement::Pg { conn, sql } = self {
            return Ok(Rows::Pg {
                rows: conn.query(sql, &v)?,
                at: 0,
            });
        }
        let s = self.lite().expect("sqlite statement");
        Ok(Rows::Lite(s.query(rusqlite::params_from_iter(v))?))
    }

    pub fn execute<P: Params>(&mut self, p: P) -> Result<usize> {
        let v = values(p)?;
        if let Statement::Pg { conn, sql } = self {
            return conn.execute(sql, &v);
        }
        self.lite()
            .expect("sqlite statement")
            .execute(rusqlite::params_from_iter(v))
    }

    pub fn exists<P: Params>(&mut self, p: P) -> Result<bool> {
        let mut rows = self.query(p)?;
        Ok(rows.next()?.is_some())
    }
}

/// Les lignes d'une requête, à parcourir avec `next`.
pub enum Rows<'s> {
    Lite(rusqlite::Rows<'s>),
    Pg { rows: Vec<pg::PgRow>, at: usize },
}

impl Rows<'_> {
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<Option<Row<'_>>> {
        match self {
            Rows::Lite(r) => Ok(r.next()?.map(Row::Lite)),
            Rows::Pg { rows, at } => {
                let r = rows.get(*at);
                *at += 1;
                Ok(r.map(Row::Pg))
            }
        }
    }
}

/// Une ligne de résultat.
pub enum Row<'r> {
    Lite(&'r rusqlite::Row<'r>),
    Pg(&'r pg::PgRow),
}

impl Row<'_> {
    pub fn get<I: RowIndex, T: FromSql>(&self, idx: I) -> Result<T> {
        match self {
            Row::Lite(r) => idx.lite(r),
            Row::Pg(r) => {
                let i = idx.pg(r)?;
                T::from_pg(r.value(i)).map_err(|e| match e {
                    PgConv::Null => {
                        Error::InvalidColumnType(i, r.name(i).to_owned(), types::Type::Null)
                    }
                    PgConv::Bad(m) => {
                        Error::FromSqlConversionFailure(i, types::Type::Text, m.into())
                    }
                })
            }
        }
    }

    /// Le nombre de colonnes.
    pub fn column_count(&self) -> usize {
        match self {
            Row::Lite(r) => r.as_ref().column_count(),
            Row::Pg(r) => r.len(),
        }
    }

    /// La valeur d'une colonne, quel qu'en soit le type (sous PostgreSQL, toujours du texte ou
    /// NULL : le protocole simple ne dit pas le type).
    pub fn get_value(&self, idx: usize) -> Result<Value> {
        match self {
            Row::Lite(r) => lift(r.get_ref(idx)?),
            Row::Pg(r) => Ok(match r.value(idx) {
                None => Value::Null,
                Some(s) => Value::Text(s.to_owned()),
            }),
        }
    }
}

/// Une colonne désignée par sa position ou son nom.
pub trait RowIndex: rusqlite::RowIndex + Copy {
    #[doc(hidden)]
    fn pg(&self, row: &pg::PgRow) -> Result<usize>;
    #[doc(hidden)]
    fn lite<T: FromSql>(self, row: &rusqlite::Row<'_>) -> Result<T> {
        row.get(self)
    }
}

impl RowIndex for usize {
    fn pg(&self, row: &pg::PgRow) -> Result<usize> {
        if *self < row.len() {
            Ok(*self)
        } else {
            Err(Error::InvalidColumnIndex(*self))
        }
    }
}

impl RowIndex for &str {
    fn pg(&self, row: &pg::PgRow) -> Result<usize> {
        row.index_of(self)
            .ok_or_else(|| Error::InvalidColumnName((*self).to_owned()))
    }
}

#[doc(hidden)]
pub enum PgConv {
    Null,
    Bad(String),
}

/// Un type lisible dans une colonne : par rusqlite (SQLite) ou depuis le texte de PostgreSQL.
pub trait FromSql: rusqlite::types::FromSql + Sized {
    #[doc(hidden)]
    fn from_pg(v: Option<&str>) -> std::result::Result<Self, PgConv>;
}

fn need(v: Option<&str>) -> std::result::Result<&str, PgConv> {
    v.ok_or(PgConv::Null)
}

fn int(s: &str) -> std::result::Result<i64, PgConv> {
    match s {
        "t" => Ok(1),
        "f" => Ok(0),
        _ => s
            .parse::<i64>()
            .map_err(|e| PgConv::Bad(format!("{s:?} is not an integer: {e}"))),
    }
}

macro_rules! from_pg_int {
    ($($t:ty),*) => {$(
        impl FromSql for $t {
            fn from_pg(v: Option<&str>) -> std::result::Result<Self, PgConv> {
                let i = int(need(v)?)?;
                <$t>::try_from(i).map_err(|_| PgConv::Bad(format!("{i} is out of range")))
            }
        }
    )*};
}
from_pg_int!(i64, i32, i16, i8, u32, u16, u8, isize);

impl FromSql for f64 {
    fn from_pg(v: Option<&str>) -> std::result::Result<Self, PgConv> {
        let s = need(v)?;
        match s {
            "Infinity" => Ok(f64::INFINITY),
            "-Infinity" => Ok(f64::NEG_INFINITY),
            _ => s
                .parse()
                .map_err(|e| PgConv::Bad(format!("{s:?} is not a number: {e}"))),
        }
    }
}

impl FromSql for f32 {
    fn from_pg(v: Option<&str>) -> std::result::Result<Self, PgConv> {
        f64::from_pg(v).map(|f| f as f32)
    }
}

impl FromSql for bool {
    fn from_pg(v: Option<&str>) -> std::result::Result<Self, PgConv> {
        Ok(int(need(v)?)? != 0)
    }
}

impl FromSql for String {
    fn from_pg(v: Option<&str>) -> std::result::Result<Self, PgConv> {
        need(v).map(str::to_owned)
    }
}

impl FromSql for Vec<u8> {
    fn from_pg(v: Option<&str>) -> std::result::Result<Self, PgConv> {
        let s = need(v)?;
        match s.strip_prefix("\\x") {
            Some(hex) => pg::unhex(hex).ok_or_else(|| PgConv::Bad("invalid bytea".into())),
            // Une colonne texte lue comme des octets.
            None => Ok(s.as_bytes().to_vec()),
        }
    }
}

impl FromSql for Value {
    fn from_pg(v: Option<&str>) -> std::result::Result<Self, PgConv> {
        Ok(match v {
            None => Value::Null,
            Some(s) => Value::Text(s.to_owned()),
        })
    }
}

impl<T: FromSql> FromSql for Option<T> {
    fn from_pg(v: Option<&str>) -> std::result::Result<Self, PgConv> {
        match v {
            None => Ok(None),
            Some(_) => T::from_pg(v).map(Some),
        }
    }
}

/// Les paramètres d'une requête (les mêmes formes que rusqlite : `params![…]`, `[]`, un tuple,
/// `&[&x, &y]`, `params_from_iter(…)`).
pub trait Params {
    #[doc(hidden)]
    fn into_values(self) -> Result<Vec<Value>>;
}

/// Un type qui peut être un paramètre. Celui de rusqlite ne sait qu'écrire dans une requête SQLite ;
/// PostgreSQL a besoin de la valeur elle-même.
pub trait ToSql {
    fn to_value(&self) -> Value;
}

fn lift(v: ValueRef<'_>) -> Result<Value> {
    Value::try_from(v).map_err(|e| Error::ToSqlConversionFailure(Box::new(e)))
}

impl ToSql for Value {
    fn to_value(&self) -> Value {
        self.clone()
    }
}

impl ToSql for str {
    fn to_value(&self) -> Value {
        Value::Text(self.to_owned())
    }
}

impl ToSql for String {
    fn to_value(&self) -> Value {
        Value::Text(self.clone())
    }
}

impl ToSql for [u8] {
    fn to_value(&self) -> Value {
        Value::Blob(self.to_vec())
    }
}

impl ToSql for Vec<u8> {
    fn to_value(&self) -> Value {
        Value::Blob(self.clone())
    }
}

impl<T: ToSql> ToSql for Option<T> {
    fn to_value(&self) -> Value {
        self.as_ref().map_or(Value::Null, ToSql::to_value)
    }
}

impl<T: ToSql + ?Sized> ToSql for &T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

macro_rules! number_params {
    ($($t:ty)+) => {$(
        impl ToSql for $t {
            fn to_value(&self) -> Value {
                Value::from(*self)
            }
        }
    )+};
}
number_params!(bool i8 i16 i32 i64 u8 u16 u32 f64);

/// Les paramètres d'une requête, chacun de son type.
macro_rules! params {
    ($($p:expr),* $(,)?) => {
        &[$(&$p as &dyn $crate::sql::ToSql),*] as &[&dyn $crate::sql::ToSql]
    };
}
pub(crate) use params;

impl Params for [&(dyn ToSql + Send + Sync); 0] {
    fn into_values(self) -> Result<Vec<Value>> {
        Ok(Vec::new())
    }
}

impl Params for &[&dyn ToSql] {
    fn into_values(self) -> Result<Vec<Value>> {
        Ok(self.iter().map(|p| p.to_value()).collect())
    }
}

impl Params for () {
    fn into_values(self) -> Result<Vec<Value>> {
        Ok(Vec::new())
    }
}

impl<T: ToSql, const N: usize> Params for &[&T; N] {
    fn into_values(self) -> Result<Vec<Value>> {
        Ok(self.iter().map(|p| p.to_value()).collect())
    }
}

macro_rules! array_params {
    ($($n:literal)+) => {$(
        impl<T: ToSql> Params for [T; $n] {
            fn into_values(self) -> Result<Vec<Value>> {
                Ok(self.iter().map(|p| p.to_value()).collect())
            }
        }
    )+};
}
array_params!(1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30 31 32);

macro_rules! tuple_params {
    ($($n:tt $t:ident),+) => {
        impl<$($t: ToSql),+> Params for ($($t,)+) {
            fn into_values(self) -> Result<Vec<Value>> {
                Ok(vec![$(self.$n.to_value()),+])
            }
        }
    };
}
tuple_params!(0 A);
tuple_params!(0 A, 1 B);
tuple_params!(0 A, 1 B, 2 C);
tuple_params!(0 A, 1 B, 2 C, 3 D);
tuple_params!(0 A, 1 B, 2 C, 3 D, 4 E);
tuple_params!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F);
tuple_params!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G);
tuple_params!(0 A, 1 B, 2 C, 3 D, 4 E, 5 F, 6 G, 7 H);

/// Des paramètres tirés d'un itérateur.
pub struct ParamsFromIter<I>(I);

pub fn params_from_iter<I>(iter: I) -> ParamsFromIter<I>
where
    I: IntoIterator,
    I::Item: ToSql,
{
    ParamsFromIter(iter)
}

impl<I> Params for ParamsFromIter<I>
where
    I: IntoIterator,
    I::Item: ToSql,
{
    fn into_values(self) -> Result<Vec<Value>> {
        Ok(self.0.into_iter().map(|p| p.to_value()).collect())
    }
}
