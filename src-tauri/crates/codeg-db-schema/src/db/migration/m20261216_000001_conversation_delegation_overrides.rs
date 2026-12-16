use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // What a `delegate_to_agent` call EXPLICITLY selected for this child
        // (model, thinking level) as JSON — written once with the child row
        // and replayed when the task is resumed, so an interrupted task comes
        // back on the model it was sent to instead of whatever the delegation
        // defaults say at resume time. NULL for every row that named neither,
        // and for every row from before: such a task resumes exactly as it
        // did before. Deliberately NOT folded into `selector_state`: that
        // column is what the session ran with and is rewritten by ordinary
        // reconnects, while this one records what the delegating agent
        // REQUIRED — the difference is what makes a silent fallback
        // detectable. Text, so a newer shape never stops an older build from
        // decoding the row.
        manager
            .alter_table(
                Table::alter()
                    .table(Conversation::Table)
                    .add_column(
                        ColumnDef::new(Conversation::DelegationOverrides)
                            .text()
                            .null(),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(Conversation::Table)
                    .drop_column(Conversation::DelegationOverrides)
                    .to_owned(),
            )
            .await
    }
}

#[derive(DeriveIden)]
enum Conversation {
    Table,
    DelegationOverrides,
}

#[cfg(test)]
mod tests {
    use sea_orm::{ConnectionTrait, Database, DbBackend, EntityTrait, Statement};
    use sea_orm_migration::MigratorTrait;

    use crate::db::entities::conversation;
    use crate::db::migration::Migrator;

    fn sql(s: &str) -> Statement {
        Statement::from_string(DbBackend::Sqlite, s.to_owned())
    }

    /// A delegation child from before reads back with no explicit selection,
    /// and one written with a selection keeps it.
    #[tokio::test]
    async fn existing_rows_read_back_without_overrides() {
        let conn = Database::connect("sqlite::memory:").await.expect("db");
        let migrations = <Migrator as MigratorTrait>::migrations();
        let idx = migrations
            .iter()
            .position(|m| m.name().contains("conversation_delegation_overrides"))
            .expect("migration is registered");
        Migrator::up(&conn, Some(idx as u32))
            .await
            .expect("legacy migrations");
        conn.execute_raw(sql(
            "INSERT INTO folder (id, name, path, last_opened_at, created_at, updated_at) VALUES \
             (1, 'repo', '/tmp/repo', '2026-10-01 00:00:00', '2026-10-01 00:00:00', \
              '2026-10-01 00:00:00')",
        ))
        .await
        .expect("legacy folder");
        conn.execute_raw(sql(
            "INSERT INTO conversation (id, folder_id, title_locked, agent_type, status, kind, \
             message_count, created_at, updated_at) VALUES \
             (7, 1, 0, 'pi', 'cancelled', 'delegate', 1, \
              '2026-10-01 00:00:00', '2026-10-01 00:00:00')",
        ))
        .await
        .expect("legacy row");

        Migrator::up(&conn, None)
            .await
            .expect("the overrides migration");

        let row = conversation::Entity::find_by_id(7)
            .one(&conn)
            .await
            .expect("row decodes")
            .expect("row exists");
        assert_eq!(row.delegation_overrides, None);

        conn.execute_raw(sql(
            "UPDATE conversation SET delegation_overrides = '{\"model\":\"a/one\"}' WHERE id = 7",
        ))
        .await
        .expect("write");
        let row = conversation::Entity::find_by_id(7)
            .one(&conn)
            .await
            .expect("row decodes")
            .expect("row exists");
        assert_eq!(
            row.delegation_overrides.as_deref(),
            Some("{\"model\":\"a/one\"}")
        );
    }
}
