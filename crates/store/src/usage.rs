//! Usage des modèles par session (table `session_usage`) : totaux affichés par `session.info`, et
//! dernière requête, référence de l'estimation du contexte.

use crate::sql::{params, OptionalExtension};

use crate::{Result, SessionId, Store};

/// Usage d'une session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SessionUsage {
    /// Tokens de prompt, sommés sur tous les appels qui ont rendu un usage.
    pub input: u64,
    /// Tokens de réponse, idem.
    pub output: u64,
    /// Appels qui ont rendu un usage.
    pub calls: u64,
    pub compressions: u64,
    /// `prompt_tokens` du dernier appel.
    pub last_prompt: u64,
    pub last_completion: u64,
    /// Lignes d'historique couvertes par le dernier appel ; `None` si l'historique a changé depuis.
    pub anchor_rows: Option<u64>,
    /// Nano-dollars facturés rapportés par le fournisseur (0 : aucun rapporté).
    pub cost_nusd: u64,
    /// Part de `input` que le fournisseur a relue de son cache de prompt (0 : aucune rapportée).
    pub cached: u64,
}

/// Un groupe de sessions : par jour (`key` = `AAAA-MM-JJ`, UTC) ou par modèle (`key` = le modèle de
/// la session). Les jetons viennent de `session_usage` (les sessions sans usage comptent zéro).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageGroup {
    pub key: String,
    pub sessions: u64,
    pub input: u64,
    pub output: u64,
    /// Appels au modèle qui ont rendu un usage.
    pub calls: u64,
    /// Dernière mise à jour d'une session du groupe, en millisecondes.
    pub last_used_ms: i64,
    /// Nano-dollars facturés rapportés par le fournisseur (0 : aucun rapporté).
    pub cost_nusd: u64,
    /// Part de `input` que le fournisseur a relue de son cache de prompt (0 : aucune rapportée).
    pub cached: u64,
}

/// Ce qu'une conversation a consommé avec un modèle (voir [`Store::month_usage`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MonthUsage {
    pub session: String,
    pub title: String,
    /// Le modèle choisi pour la conversation (l'alias du routage automatique, peut-être).
    pub session_model: String,
    pub hidden: bool,
    /// Le modèle qui a servi.
    pub model: String,
    pub input: u64,
    pub output: u64,
    pub cost_nusd: u64,
    /// Messages de la personne et résultats d'outils de toute la conversation.
    pub messages: u64,
    pub tool_results: u64,
}

/// Sessions et messages d'une période.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UsageCounts {
    pub sessions: u64,
    pub messages: u64,
}

/// Colonnes communes aux deux regroupements ; `?1` : début de la période (ms), `?2` : profil ou
/// NULL pour tous.
const USAGE_SELECT: &str = "COUNT(*) AS sessions, \
     COALESCE(SUM(u.input), 0) AS input, COALESCE(SUM(u.output), 0) AS output, \
     COALESCE(SUM(u.calls), 0) AS calls, COALESCE(MAX(s.updated_at), 0) AS last_used, COALESCE(SUM(u.cost_nusd), 0) AS cost, \
     COALESCE(SUM(u.cached), 0) AS cached \
     FROM sessions s LEFT JOIN session_usage u ON u.session_id = s.id \
     WHERE s.created_at >= ?1 AND (?2 IS NULL OR s.profile = ?2)";

fn group_from_row(r: &crate::sql::Row<'_>) -> crate::sql::Result<UsageGroup> {
    let n = |i: usize| -> crate::sql::Result<u64> { Ok(r.get::<_, i64>(i)?.max(0) as u64) };
    Ok(UsageGroup {
        key: r.get(0)?,
        sessions: n(1)?,
        input: n(2)?,
        output: n(3)?,
        calls: n(4)?,
        last_used_ms: r.get(5)?,
        cost_nusd: n(6)?,
        cached: n(7)?,
    })
}

fn to_i64(v: u64) -> i64 {
    i64::try_from(v).unwrap_or(i64::MAX)
}

impl Store {
    /// L'usage de la session (zéros si rien n'est enregistré).
    pub async fn session_usage(&self, id: &SessionId) -> Result<SessionUsage> {
        let id = id.0.clone();
        self.read(move |conn| {
            let row = conn
                .query_row(
                    "SELECT input, output, calls, compressions, last_prompt, last_completion, \
                     anchor_rows, cost_nusd, cached FROM session_usage WHERE session_id = ?1",
                    params![id],
                    |r| {
                        Ok(SessionUsage {
                            input: r.get::<_, i64>(0)?.max(0) as u64,
                            output: r.get::<_, i64>(1)?.max(0) as u64,
                            calls: r.get::<_, i64>(2)?.max(0) as u64,
                            compressions: r.get::<_, i64>(3)?.max(0) as u64,
                            last_prompt: r.get::<_, i64>(4)?.max(0) as u64,
                            last_completion: r.get::<_, i64>(5)?.max(0) as u64,
                            anchor_rows: r.get::<_, Option<i64>>(6)?.map(|v| v.max(0) as u64),
                            cost_nusd: r.get::<_, i64>(7)?.max(0) as u64,
                            cached: r.get::<_, i64>(8)?.max(0) as u64,
                        })
                    },
                )
                .optional()?;
            Ok(row.unwrap_or_default())
        })
        .await
    }

    /// Ce que la session a consommé, par modèle qui a servi les appels : `(modèle, entrée, sortie,
    /// nano-dollars facturés rapportés par le fournisseur)`.
    pub async fn session_models_usage(
        &self,
        id: &SessionId,
    ) -> Result<Vec<(String, u64, u64, u64)>> {
        let id = id.0.clone();
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT model, input, output, cost_nusd FROM session_model_usage \
                 WHERE session_id = ?1 ORDER BY model",
            )?;
            let rows = stmt
                .query_map(params![id], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?.max(0) as u64,
                        r.get::<_, i64>(2)?.max(0) as u64,
                        r.get::<_, i64>(3)?.max(0) as u64,
                    ))
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Ajoute un appel au modèle aux totaux et déplace l'ancre. Une session inconnue ne fait rien.
    pub async fn record_session_usage(
        &self,
        id: &SessionId,
        prompt: u64,
        completion: u64,
        cost_nusd: u64,
        anchor_rows: u64,
    ) -> Result<()> {
        self.record_session_usage_as(
            id,
            None,
            None,
            prompt,
            completion,
            cost_nusd,
            0,
            anchor_rows,
        )
        .await
    }

    /// Comme [`Store::record_session_usage`], avec le modèle qui a réellement servi l'appel quand il
    /// diffère de celui de la session (routage automatique : la session nomme `auto`, l'appel est allé
    /// à un modèle de palier). Les registres du jour (`usage_ledger`, `user_ledger`), d'où viennent les
    /// prix et les plafonds en dollars, comptent alors sous ce modèle.
    #[allow(clippy::too_many_arguments)]
    pub async fn record_session_usage_as(
        &self,
        id: &SessionId,
        model: Option<&str>,
        tier: Option<&str>,
        prompt: u64,
        completion: u64,
        cost_nusd: u64,
        cached: u64,
        anchor_rows: u64,
    ) -> Result<()> {
        let id = id.0.clone();
        let (model, tier) = (model.map(str::to_owned), tier.map(str::to_owned));
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO session_usage (session_id, input, output, calls, last_prompt, \
                 last_completion, anchor_rows, cost_nusd, cached) \
                 SELECT id, ?2, ?3, 1, ?2, ?3, ?4, ?5, ?6 FROM sessions WHERE id = ?1 \
                 ON CONFLICT(session_id) DO UPDATE SET input = input + ?2, output = output + ?3, \
                 calls = calls + 1, last_prompt = ?2, last_completion = ?3, anchor_rows = ?4, \
                 cost_nusd = cost_nusd + ?5, cached = cached + ?6",
                params![
                    id,
                    to_i64(prompt),
                    to_i64(completion),
                    to_i64(anchor_rows),
                    to_i64(cost_nusd),
                    to_i64(cached)
                ],
            )?;
            conn.execute(
                "INSERT INTO usage_ledger (day, profile, model, input, output, cost_nusd) \
                 SELECT date('now'), profile, COALESCE(?5, model), ?2, ?3, ?4 FROM sessions WHERE id = ?1 \
                 ON CONFLICT(day, profile, model) DO UPDATE SET input = input + ?2, output = output + ?3, \
                 cost_nusd = cost_nusd + ?4",
                params![id, to_i64(prompt), to_i64(completion), to_i64(cost_nusd), model],
            )?;
            // Un appel routé, par palier (`routing_usage`).
            if let (Some(tier), Some(model)) = (&tier, &model) {
                conn.execute(
                    "INSERT INTO routing_usage (day, profile, tier, model, input, output, calls, cost_nusd) \
                     SELECT date('now'), profile, ?6, ?5, ?2, ?3, 1, ?4 FROM sessions WHERE id = ?1 \
                     ON CONFLICT(day, profile, tier, model) DO UPDATE SET input = input + ?2, \
                     output = output + ?3, calls = calls + 1, cost_nusd = cost_nusd + ?4",
                    params![id, to_i64(prompt), to_i64(completion), to_i64(cost_nusd), model, tier],
                )?;
            }
            // Le même appel, par modèle qui l'a servi (statistiques par modèle).
            conn.execute(
                "INSERT INTO session_model_usage (session_id, model, input, output, calls, cost_nusd, cached) \
                 SELECT id, COALESCE(?5, model), ?2, ?3, 1, ?4, ?6 FROM sessions WHERE id = ?1 \
                 ON CONFLICT(session_id, model) DO UPDATE SET input = input + ?2, output = output + ?3, \
                 calls = calls + 1, cost_nusd = cost_nusd + ?4, cached = cached + ?6",
                params![id, to_i64(prompt), to_i64(completion), to_i64(cost_nusd), model, to_i64(cached)],
            )?;
            // Le login propriétaire de la session (plafonds `enterprise.user_daily_*`, rapports par login).
            conn.execute(
                "INSERT INTO user_ledger (day, login, model, input, output, cost_nusd) \
                 SELECT date('now'), owner, COALESCE(?5, model), ?2, ?3, ?4 FROM sessions WHERE id = ?1 AND owner IS NOT NULL \
                 ON CONFLICT(day, login, model) DO UPDATE SET input = input + ?2, output = output + ?3, \
                 cost_nusd = cost_nusd + ?4",
                params![id, to_i64(prompt), to_i64(completion), to_i64(cost_nusd), model],
            )?;
            Ok(())
        })
        .await
    }

    /// Un appel au modèle ROUTEUR du routage automatique (`routing.auto`), facturé au même titre que
    /// les tours : il s'ajoute aux totaux de la session `id` (sans toucher à l'ancre du contexte, qu'il
    /// ne décrit pas), à ses lignes par modèle et aux registres du jour, sous le modèle `model`. Pour un
    /// sous-agent, `id` est la session de son parent. Une session inconnue ne fait rien.
    pub async fn record_router_usage(
        &self,
        id: &SessionId,
        model: &str,
        input: u64,
        output: u64,
        cost_nusd: u64,
    ) -> Result<()> {
        self.record_side_usage(id, model, Some("router"), input, output, cost_nusd)
            .await
    }

    /// Une génération d'image, de vidéo ou de voix : facturée comme un appel de la session, sous le
    /// modèle `model`, sans toucher à l'ancre du contexte.
    pub async fn record_media_usage(
        &self,
        id: &SessionId,
        model: &str,
        input: u64,
        output: u64,
        cost_nusd: u64,
    ) -> Result<()> {
        self.record_side_usage(id, model, None, input, output, cost_nusd)
            .await
    }

    /// La réponse d'un modèle dans une comparaison (`compare.start`) : payée par la session, qu'on la
    /// garde ou non, sans toucher à l'ancre du contexte.
    pub async fn record_compare_usage(
        &self,
        id: &SessionId,
        model: &str,
        input: u64,
        output: u64,
        cost_nusd: u64,
    ) -> Result<()> {
        self.record_side_usage(id, model, None, input, output, cost_nusd)
            .await
    }

    /// Un appel hors de la conversation ; avec `tier`, il compte aussi dans `routing_usage`.
    async fn record_side_usage(
        &self,
        id: &SessionId,
        model: &str,
        tier: Option<&'static str>,
        input: u64,
        output: u64,
        cost_nusd: u64,
    ) -> Result<()> {
        let (id, model) = (id.0.clone(), model.to_owned());
        self.write(move |conn| {
            let (i, o, c) = (to_i64(input), to_i64(output), to_i64(cost_nusd));
            conn.execute(
                "INSERT INTO session_usage (session_id, input, output, calls, cost_nusd) \
                 SELECT id, ?2, ?3, 1, ?4 FROM sessions WHERE id = ?1 \
                 ON CONFLICT(session_id) DO UPDATE SET input = input + ?2, output = output + ?3, \
                 calls = calls + 1, cost_nusd = cost_nusd + ?4",
                params![id, i, o, c],
            )?;
            conn.execute(
                "INSERT INTO session_model_usage (session_id, model, input, output, calls, cost_nusd) \
                 SELECT id, ?5, ?2, ?3, 1, ?4 FROM sessions WHERE id = ?1 \
                 ON CONFLICT(session_id, model) DO UPDATE SET input = input + ?2, output = output + ?3, \
                 calls = calls + 1, cost_nusd = cost_nusd + ?4",
                params![id, i, o, c, model],
            )?;
            if let Some(tier) = tier {
                conn.execute(
                    "INSERT INTO routing_usage (day, profile, tier, model, input, output, calls, cost_nusd) \
                     SELECT date('now'), profile, ?6, ?5, ?2, ?3, 1, ?4 FROM sessions WHERE id = ?1 \
                     ON CONFLICT(day, profile, tier, model) DO UPDATE SET input = input + ?2, \
                     output = output + ?3, calls = calls + 1, cost_nusd = cost_nusd + ?4",
                    params![id, i, o, c, model, tier],
                )?;
            }
            conn.execute(
                "INSERT INTO usage_ledger (day, profile, model, input, output, cost_nusd) \
                 SELECT date('now'), profile, ?5, ?2, ?3, ?4 FROM sessions WHERE id = ?1 \
                 ON CONFLICT(day, profile, model) DO UPDATE SET input = input + ?2, output = output + ?3, \
                 cost_nusd = cost_nusd + ?4",
                params![id, i, o, c, model],
            )?;
            conn.execute(
                "INSERT INTO user_ledger (day, login, model, input, output, cost_nusd) \
                 SELECT date('now'), owner, ?5, ?2, ?3, ?4 FROM sessions WHERE id = ?1 AND owner IS NOT NULL \
                 ON CONFLICT(day, login, model) DO UPDATE SET input = input + ?2, output = output + ?3, \
                 cost_nusd = cost_nusd + ?4",
                params![id, i, o, c, model],
            )?;
            Ok(())
        })
        .await
    }

    /// Ajoute des tokens au registre du jour (appels d'un sous-agent, qui n'ont pas de ligne
    /// `session_usage`).
    pub async fn ledger_add(
        &self,
        profile: &str,
        model: &str,
        input: u64,
        output: u64,
        cost_nusd: u64,
    ) -> Result<()> {
        let (profile, model) = (profile.to_owned(), model.to_owned());
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO usage_ledger (day, profile, model, input, output, cost_nusd) \
                 VALUES (date('now'), ?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT(day, profile, model) DO UPDATE SET input = input + ?3, output = output + ?4, \
                 cost_nusd = cost_nusd + ?5",
                params![profile, model, to_i64(input), to_i64(output), to_i64(cost_nusd)],
            )?;
            Ok(())
        })
        .await
    }

    /// Les tokens d'aujourd'hui (jour UTC) par modèle, pour `profile` (`None` : tous les profils) :
    /// `(modèle, entrée, sortie, nano-dollars facturés rapportés par le fournisseur)`.
    pub async fn ledger_today(
        &self,
        profile: Option<&str>,
    ) -> Result<Vec<(String, u64, u64, u64)>> {
        let profile = profile.map(str::to_owned);
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT model, SUM(input), SUM(output), SUM(cost_nusd) FROM usage_ledger \
                 WHERE day = date('now') AND (?1 IS NULL OR profile = ?1) GROUP BY model",
            )?;
            let rows = stmt
                .query_map(params![profile], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?.max(0) as u64,
                        r.get::<_, i64>(2)?.max(0) as u64,
                        r.get::<_, i64>(3)?.max(0) as u64,
                    ))
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Le registre par modèle, du jour `from` compris au jour `to` exclu (`AAAA-MM-JJ`, UTC) : `(modèle,
    /// entrée, sortie, nano-dollars facturés)`.
    pub async fn ledger_between(
        &self,
        profile: Option<&str>,
        from: &str,
        to: &str,
    ) -> Result<Vec<(String, u64, u64, u64)>> {
        let (profile, from, to) = (profile.map(str::to_owned), from.to_owned(), to.to_owned());
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT model, SUM(input), SUM(output), SUM(cost_nusd) FROM usage_ledger \
                 WHERE day >= ?2 AND day < ?3 AND (?1 IS NULL OR profile = ?1) \
                 GROUP BY model ORDER BY model",
            )?;
            let rows = stmt
                .query_map(params![profile, from, to], |r| {
                    let n = |i: usize| -> crate::sql::Result<u64> {
                        Ok(r.get::<_, i64>(i)?.max(0) as u64)
                    };
                    Ok((r.get(0)?, n(1)?, n(2)?, n(3)?))
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Les conversations créées entre deux instants (ms), une ligne par modèle qui les a servies. `owner` : les
    /// siennes et celles sans propriétaire.
    pub async fn month_usage(
        &self,
        from_ms: i64,
        to_ms: i64,
        profile: Option<&str>,
        owner: Option<&str>,
    ) -> Result<Vec<MonthUsage>> {
        let (profile, owner) = (profile.map(str::to_owned), owner.map(str::to_owned));
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT s.id, COALESCE(s.title, ''), s.model, s.hidden, m.model, m.input, m.output, m.cost_nusd, \
                 (SELECT COUNT(*) FROM messages x WHERE x.session_id = s.id AND x.role = 'user'), \
                 (SELECT COUNT(*) FROM messages x WHERE x.session_id = s.id AND x.role = 'tool') \
                 FROM sessions s JOIN session_model_usage m ON m.session_id = s.id \
                 WHERE s.created_at >= ?1 AND s.created_at < ?2 AND (?3 IS NULL OR s.profile = ?3) \
                 AND (?4 IS NULL OR s.owner IS NULL OR s.owner = ?4) ORDER BY s.id, m.model",
            )?;
            let rows = stmt
                .query_map(params![from_ms, to_ms, profile, owner], |r| {
                    let n = |i: usize| -> crate::sql::Result<u64> {
                        Ok(r.get::<_, i64>(i)?.max(0) as u64)
                    };
                    Ok(MonthUsage {
                        session: r.get(0)?,
                        title: r.get(1)?,
                        session_model: r.get(2)?,
                        hidden: r.get::<_, i64>(3)? != 0,
                        model: r.get(4)?,
                        input: n(5)?,
                        output: n(6)?,
                        cost_nusd: n(7)?,
                        messages: n(8)?,
                        tool_results: n(9)?,
                    })
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Le registre des `days` derniers jours (jour UTC, aujourd'hui compris) : une ligne par
    /// `(jour, profil, modèle)`, pour `profile` (`None` : tous les profils), du plus ancien au plus récent.
    pub async fn ledger_range(
        &self,
        profile: Option<&str>,
        days: u32,
    ) -> Result<Vec<(String, String, String, u64, u64, u64)>> {
        let profile = profile.map(str::to_owned);
        let back = format!("-{} days", days.saturating_sub(1));
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT day, profile, model, input, output, cost_nusd FROM usage_ledger \
                 WHERE day >= date('now', ?2) AND (?1 IS NULL OR profile = ?1) \
                 ORDER BY day, profile, model",
            )?;
            let rows = stmt
                .query_map(params![profile, back], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?.max(0) as u64,
                        r.get::<_, i64>(4)?.max(0) as u64,
                        r.get::<_, i64>(5)?.max(0) as u64,
                    ))
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Le routage automatique des `days` derniers jours : `(palier, modèle, entrée, sortie, appels,
    /// nano-dollars facturés)`, pour `profile` (`None` : tous). Les paliers sont `simple`,
    /// `intermediate`, `complex` et `router`.
    pub async fn routing_range(
        &self,
        profile: Option<&str>,
        days: u32,
    ) -> Result<Vec<(String, String, u64, u64, u64, u64)>> {
        let profile = profile.map(str::to_owned);
        let back = format!("-{} days", days.saturating_sub(1));
        self.read(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT tier, model, SUM(input), SUM(output), SUM(calls), SUM(cost_nusd) \
                 FROM routing_usage WHERE day >= date('now', ?2) AND (?1 IS NULL OR profile = ?1) \
                 GROUP BY tier, model ORDER BY tier, model",
            )?;
            let rows = stmt
                .query_map(params![profile, back], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?.max(0) as u64,
                        r.get::<_, i64>(3)?.max(0) as u64,
                        r.get::<_, i64>(4)?.max(0) as u64,
                        r.get::<_, i64>(5)?.max(0) as u64,
                    ))
                })?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// Une compression de plus ; l'ancre est effacée (l'historique a changé).
    pub async fn note_compression(&self, id: &SessionId) -> Result<()> {
        let id = id.0.clone();
        self.write(move |conn| {
            conn.execute(
                "INSERT INTO session_usage (session_id, compressions) \
                 SELECT id, 1 FROM sessions WHERE id = ?1 \
                 ON CONFLICT(session_id) DO UPDATE SET compressions = compressions + 1, \
                 anchor_rows = NULL",
                params![id],
            )?;
            Ok(())
        })
        .await
    }

    /// Efface l'ancre (l'historique ou le modèle a changé).
    pub async fn clear_usage_anchor(&self, id: &SessionId) -> Result<()> {
        let id = id.0.clone();
        self.write(move |conn| {
            conn.execute(
                "UPDATE session_usage SET anchor_rows = NULL WHERE session_id = ?1",
                params![id],
            )?;
            Ok(())
        })
        .await
    }

    /// L'usage par jour (UTC, du plus ancien au plus récent) des sessions créées depuis `since_ms`,
    /// pour `profile` (`None` : tous les profils).
    pub async fn usage_by_day(
        &self,
        profile: Option<&str>,
        since_ms: i64,
    ) -> Result<Vec<UsageGroup>> {
        let profile = profile.map(str::to_owned);
        self.read(move |conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT date(s.created_at / 1000, 'unixepoch') AS key, {USAGE_SELECT} \
                 GROUP BY key ORDER BY key"
            ))?;
            let rows = stmt
                .query_map(params![since_ms, profile], group_from_row)?
                .collect::<crate::sql::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .await
    }

    /// L'usage par modèle qui a SERVI les appels (avec le routage automatique : les modèles des paliers
    /// et le routeur, jamais l'alias `auto`), le plus gros consommateur de jetons d'abord. `sessions`
    /// compte les sessions qui ont utilisé le modèle ; une session sans aucun usage compte, à zéro,
    /// sous son modèle.
    pub async fn usage_by_model(
        &self,
        profile: Option<&str>,
        since_ms: i64,
    ) -> Result<Vec<UsageGroup>> {
        let profile = profile.map(str::to_owned);
        self.read(move |conn| {
            let mut out: Vec<UsageGroup> = Vec::new();
            for sql in [
                "SELECT m.model AS key, COUNT(*), COALESCE(SUM(m.input), 0), COALESCE(SUM(m.output), 0), \
                 COALESCE(SUM(m.calls), 0), COALESCE(MAX(s.updated_at), 0), COALESCE(SUM(m.cost_nusd), 0), \
                 COALESCE(SUM(m.cached), 0) \
                 FROM session_model_usage m JOIN sessions s ON s.id = m.session_id \
                 WHERE s.created_at >= ?1 AND (?2 IS NULL OR s.profile = ?2) GROUP BY m.model",
                "SELECT s.model AS key, COUNT(*), 0, 0, 0, COALESCE(MAX(s.updated_at), 0), 0, 0 \
                 FROM sessions s \
                 WHERE s.created_at >= ?1 AND (?2 IS NULL OR s.profile = ?2) \
                 AND NOT EXISTS (SELECT 1 FROM session_model_usage m WHERE m.session_id = s.id) \
                 GROUP BY s.model",
            ] {
                let mut stmt = conn.prepare(sql)?;
                let rows = stmt
                    .query_map(params![since_ms, profile], group_from_row)?
                    .collect::<crate::sql::Result<Vec<_>>>()?;
                for g in rows {
                    match out.iter_mut().find(|o| o.key == g.key) {
                        Some(o) => {
                            o.sessions += g.sessions;
                            o.input += g.input;
                            o.output += g.output;
                            o.calls += g.calls;
                            o.last_used_ms = o.last_used_ms.max(g.last_used_ms);
                            o.cost_nusd += g.cost_nusd;
                            o.cached += g.cached;
                        }
                        None => out.push(g),
                    }
                }
            }
            out.sort_by(|a, b| {
                (b.input + b.output)
                    .cmp(&(a.input + a.output))
                    .then_with(|| a.key.cmp(&b.key))
            });
            Ok(out)
        })
        .await
    }

    /// Sessions créées depuis `since_ms` et leurs messages (cachés compris, comme `message_count`).
    pub async fn usage_counts(&self, profile: Option<&str>, since_ms: i64) -> Result<UsageCounts> {
        let profile = profile.map(str::to_owned);
        self.read(move |conn| {
            let (sessions, messages): (i64, i64) = conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM((SELECT COUNT(*) FROM messages m \
                        WHERE m.session_id = s.id)), 0) \
                 FROM sessions s WHERE s.created_at >= ?1 AND (?2 IS NULL OR s.profile = ?2)",
                params![since_ms, profile],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            Ok(UsageCounts {
                sessions: sessions.max(0) as u64,
                messages: messages.max(0) as u64,
            })
        })
        .await
    }
}

/// Les dollars d'une ligne du registre : ce que le fournisseur a réellement facturé quand il l'a rapporté
/// (`cost_nusd`, en nano-dollars), sinon l'estimation jetons × tarif (`price` : entrée, sortie, par million
/// de tokens). `None` : rien de facturé rapporté et aucun tarif.
pub fn ledger_usd(
    price: Option<(f64, f64)>,
    input: u64,
    output: u64,
    cost_nusd: u64,
) -> Option<f64> {
    if cost_nusd > 0 {
        return Some(cost_nusd as f64 / 1e9);
    }
    price.map(|(pi, po)| (input as f64 * pi + output as f64 * po) / 1_000_000.0)
}

#[cfg(test)]
mod ledger_tests {
    use super::*;

    #[tokio::test]
    async fn the_ledger_sums_main_and_child_calls_per_model_and_profile() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).unwrap();
        let rec = store
            .create_session(crate::NewSession {
                model: "m1".into(),
                system_prompt: String::new(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            })
            .await
            .unwrap();
        store
            .record_session_usage(&rec.id, 100, 10, 2_000, 1)
            .await
            .unwrap();
        store
            .record_session_usage(&rec.id, 50, 5, 500, 2)
            .await
            .unwrap();
        store
            .ledger_add("default", "m2", 7, 3, 1_500)
            .await
            .unwrap();
        let mut all = store.ledger_today(None).await.unwrap();
        all.sort();
        assert_eq!(
            all,
            vec![("m1".into(), 150, 15, 2_500), ("m2".into(), 7, 3, 1_500)]
        );
        assert!(store.ledger_today(Some("nobody")).await.unwrap().is_empty());
        // Le coût facturé s'ajoute aussi au total de la session et à ses regroupements.
        assert_eq!(store.session_usage(&rec.id).await.unwrap().cost_nusd, 2_500);
        let by_model = store.usage_by_model(None, 0).await.unwrap();
        assert_eq!(by_model[0].cost_nusd, 2_500);
    }

    #[tokio::test]
    async fn a_routed_call_is_counted_under_the_model_that_served_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).unwrap();
        let rec = store
            .create_session(crate::NewSession {
                model: "auto".into(),
                system_prompt: String::new(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            })
            .await
            .unwrap();
        store
            .record_session_usage_as(&rec.id, Some("strong"), Some("complex"), 100, 10, 0, 80, 1)
            .await
            .unwrap();
        store
            .record_session_usage_as(&rec.id, None, None, 5, 1, 0, 0, 2)
            .await
            .unwrap();
        let mut all = store.ledger_today(None).await.unwrap();
        all.sort();
        // The session still names the routing alias; the ledger names the tier model.
        assert_eq!(
            all,
            vec![("auto".into(), 5, 1, 0), ("strong".into(), 100, 10, 0)]
        );
        assert_eq!(store.session_usage(&rec.id).await.unwrap().input, 105);
        // By model (the session statistics): the tier's model, not the alias, plus the call without a tier.
        let by_model = store.usage_by_model(None, 0).await.unwrap();
        let get = |k: &str| {
            by_model
                .iter()
                .find(|g| g.key == k)
                .map(|g| (g.input, g.calls))
        };
        assert_eq!(get("strong"), Some((100, 1)));
        // What the provider read from its cache follows the same path.
        assert_eq!(store.session_usage(&rec.id).await.unwrap().cached, 80);
        assert_eq!(by_model.iter().map(|g| g.cached).sum::<u64>(), 80);
        assert_eq!(get("auto"), Some((5, 1)));
        // By tier: only the routed call.
        assert_eq!(
            store.routing_range(None, 1).await.unwrap(),
            vec![("complex".into(), "strong".into(), 100, 10, 1, 0)]
        );
    }

    #[tokio::test]
    async fn the_router_call_is_counted_everywhere_under_its_own_model() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("t.db")).unwrap();
        let rec = store
            .create_session(crate::NewSession {
                model: "auto".into(),
                system_prompt: String::new(),
                tools_json: "[]".into(),
                mcp_tools_json: "[]".into(),
                cwd: None,
            })
            .await
            .unwrap();
        store
            .record_session_usage_as(
                &rec.id,
                Some("strong"),
                Some("complex"),
                100,
                10,
                5_000,
                0,
                3,
            )
            .await
            .unwrap();
        store
            .record_router_usage(&rec.id, "jev", 400, 0, 17_600)
            .await
            .unwrap();
        // The session total includes the router, and its context anchor is untouched.
        let u = store.session_usage(&rec.id).await.unwrap();
        assert_eq!(
            (u.input, u.output, u.calls, u.cost_nusd),
            (500, 10, 2, 22_600)
        );
        assert_eq!((u.last_prompt, u.anchor_rows), (100, Some(3)));
        let mut ledger = store.ledger_today(None).await.unwrap();
        ledger.sort();
        assert_eq!(
            ledger,
            vec![
                ("jev".into(), 400, 0, 17_600),
                ("strong".into(), 100, 10, 5_000)
            ]
        );
        let mut tiers = store.routing_range(None, 1).await.unwrap();
        tiers.sort();
        assert_eq!(
            tiers,
            vec![
                ("complex".into(), "strong".into(), 100, 10, 1, 5_000),
                ("router".into(), "jev".into(), 400, 0, 1, 17_600),
            ]
        );
        // An unknown session (or a sub-agent whose parent is gone) changes nothing.
        store
            .record_router_usage(&SessionId("nope".into()), "jev", 1, 1, 1)
            .await
            .unwrap();
        assert_eq!(store.ledger_today(None).await.unwrap().len(), 2);
    }
}
