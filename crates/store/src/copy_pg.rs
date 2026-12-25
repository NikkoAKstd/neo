//! Copie d'une base SQLite dans une base PostgreSQL vide : le passage d'une installation existante
//! à la haute disponibilité (`neo db copy-to-postgres`).
//!
//! Chaque table est lue par paquets (dans l'ordre de ses `rowid`) et écrite telle quelle, colonne
//! par colonne (celles des deux côtés). Les tables sont prises dans l'ordre de leurs clés
//! étrangères. À la fin, les séquences des colonnes IDENTITY repartent après le plus grand
//! identifiant copié. La destination doit être vide : la copie n'est pas atomique, une copie
//! interrompue se recommence sur un schéma vidé.

use crate::sql::{params_from_iter, types::Value, Connection};
use crate::{Result, Store, StoreError};

/// Lignes lues puis écrites d'un coup.
const CHUNK: usize = 200;

/// Ce que la copie a fait : (table, lignes).
#[derive(Debug, Clone, Default)]
pub struct CopyReport {
    pub tables: Vec<(String, u64)>,
}

fn sqlite_tables(c: &Connection) -> Result<Vec<(String, Vec<String>)>> {
    let names: Vec<String> = {
        let mut s = c.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' \
             AND name NOT LIKE 'messages_fts%' ORDER BY name",
        )?;
        let r = s.query_map([], |r| r.get(0))?;
        r.collect::<crate::sql::Result<_>>()?
    };
    // L'ordre des clés étrangères : une table vient après celles qu'elle désigne.
    let mut deps: Vec<(String, Vec<String>)> = Vec::new();
    for n in &names {
        let mut s = c.prepare(&format!(
            "SELECT \"table\" FROM pragma_foreign_key_list('{n}')"
        ))?;
        let r = s.query_map([], |r| r.get::<_, String>(0))?;
        let d: Vec<String> = r.collect::<crate::sql::Result<_>>()?;
        deps.push((n.clone(), d.into_iter().filter(|t| t != n).collect()));
    }
    let mut out: Vec<(String, Vec<String>)> = Vec::new();
    while !deps.is_empty() {
        let before = deps.len();
        let mut k = 0;
        while k < deps.len() {
            if deps[k]
                .1
                .iter()
                .all(|d| out.iter().any(|(o, _)| o == d) || !names.contains(d))
            {
                let (n, _) = deps.remove(k);
                out.push((n, Vec::new()));
            } else {
                k += 1;
            }
        }
        if deps.len() == before {
            // Un cycle : le reste dans l'ordre alphabétique (PostgreSQL le refusera s'il compte).
            out.extend(deps.drain(..).map(|(n, _)| (n, Vec::new())));
        }
    }
    for (n, cols) in &mut out {
        let mut s = c.prepare(&format!("SELECT name FROM pragma_table_info('{n}')"))?;
        let r = s.query_map([], |r| r.get(0))?;
        *cols = r.collect::<crate::sql::Result<_>>()?;
    }
    Ok(out)
}

fn quote(id: &str) -> String {
    format!("\"{}\"", id.replace('"', "\"\""))
}

impl Store {
    /// Copie toute cette base (SQLite) dans `dest` (PostgreSQL, schéma à jour et vide).
    pub async fn copy_into_postgres(&self, dest: &Store) -> Result<CopyReport> {
        if self.is_postgres() || !dest.is_postgres() {
            return Err(StoreError::InvalidContent(
                "the copy goes from a SQLite database to a PostgreSQL one".into(),
            ));
        }
        // Toute table remplie compte, sauf la version du schéma et le tableau Kanban qu'il crée.
        let used: Vec<String> = dest
            .read(|c| {
                let names: Vec<String> = {
                    let mut s = c.prepare(
                        "SELECT table_name FROM information_schema.tables \
                         WHERE table_schema = current_schema() AND table_type = 'BASE TABLE' \
                         AND table_name NOT IN ('neo_schema', 'kanban_boards') ORDER BY 1",
                    )?;
                    let r = s.query_map([], |r| r.get(0))?;
                    r.collect::<crate::sql::Result<_>>()?
                };
                let mut used = Vec::new();
                for n in names {
                    let sql = format!("SELECT EXISTS (SELECT 1 FROM {})", quote(&n));
                    if c.query_row(&sql, [], |r| r.get::<_, bool>(0))? {
                        used.push(n);
                    }
                }
                Ok(used)
            })
            .await?;
        if !used.is_empty() {
            return Err(StoreError::Conflict(format!(
                "the PostgreSQL database already holds data ({}): copy into an empty one",
                used.join(", ")
            )));
        }
        // Le tableau Kanban créé avec le schéma reviendra avec les données.
        dest.write(|c| Ok(c.execute("DELETE FROM kanban_boards", [])?))
            .await?;

        let tables = self.read(|c| sqlite_tables(c)).await?;
        let mut report = CopyReport::default();
        for (table, lite_cols) in tables {
            let t = table.clone();
            let pg_cols: Vec<String> = dest
                .read(move |c| {
                    let mut s = c.prepare(
                        "SELECT column_name FROM information_schema.columns \
                         WHERE table_schema = current_schema() AND table_name = ?1 \
                         AND is_generated = 'NEVER' AND (identity_generation IS NULL OR identity_generation <> 'ALWAYS')",
                    )?;
                    let r = s.query_map([&t], |r| r.get(0))?;
                    Ok(r.collect::<crate::sql::Result<_>>()?)
                })
                .await?;
            if pg_cols.is_empty() {
                continue; // propre à SQLite
            }
            let cols: Vec<String> = lite_cols
                .into_iter()
                .filter(|c| pg_cols.contains(c))
                .collect();
            let list = cols.iter().map(|c| quote(c)).collect::<Vec<_>>().join(", ");
            let mut last: i64 = i64::MIN;
            let mut copied = 0u64;
            loop {
                let (sql_read, n) = (
                    format!("SELECT rowid, {list} FROM {} WHERE rowid > ?1 ORDER BY rowid LIMIT {CHUNK}", quote(&table)),
                    cols.len(),
                );
                let rows: Vec<(i64, Vec<Value>)> = self
                    .read(move |c| {
                        let mut s = c.prepare(&sql_read)?;
                        let r = s.query_map([last], |r| {
                            let mut v = Vec::with_capacity(n);
                            for i in 0..n {
                                v.push(r.get_value(i + 1)?);
                            }
                            Ok((r.get(0)?, v))
                        })?;
                        Ok(r.collect::<crate::sql::Result<_>>()?)
                    })
                    .await?;
                let Some((max, _)) = rows.last() else { break };
                last = *max;
                let count = rows.len() as u64;
                let mut values: Vec<Value> = Vec::with_capacity(rows.len() * n);
                let mut tuples = Vec::with_capacity(rows.len());
                for (_, row) in rows {
                    let base = values.len();
                    tuples.push(format!(
                        "({})",
                        (1..=n)
                            .map(|k| format!("?{}", base + k))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                    values.extend(row);
                }
                let insert = format!(
                    "INSERT INTO {} ({list}) VALUES {}",
                    quote(&table),
                    tuples.join(", ")
                );
                let tname = table.clone();
                dest.write(move |c| {
                    c.execute(&insert, params_from_iter(values))
                        .map_err(|e| StoreError::InvalidContent(format!("copying {tname}: {e}")))
                })
                .await?;
                copied += count;
            }
            report.tables.push((table, copied));
        }
        // Les identifiants suivants partent après les copiés.
        dest.write(|c| {
            let ids: Vec<(String, String)> = {
                let mut s = c.prepare(
                    "SELECT table_name, column_name FROM information_schema.columns \
                     WHERE table_schema = current_schema() AND is_identity = 'YES'",
                )?;
                let r = s.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
                r.collect::<crate::sql::Result<_>>()?
            };
            for (t, col) in ids {
                c.query_row(
                    &format!(
                        "SELECT setval(pg_get_serial_sequence(?1, ?2), \
                         COALESCE((SELECT MAX({}) FROM {}), 0) + 1, 1 = 0)",
                        quote(&col),
                        quote(&t)
                    ),
                    [&t, &col],
                    |_| Ok(()),
                )?;
            }
            Ok(())
        })
        .await?;
        Ok(report)
    }
}
