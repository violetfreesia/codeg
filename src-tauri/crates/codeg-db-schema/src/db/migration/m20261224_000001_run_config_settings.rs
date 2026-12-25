use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

/// `run_config_settings`: the extra fields an IntelliJ-style run configuration
/// needs, kept beside `folder_command` so the existing table, entity and
/// service stay untouched (and work-task settle commands keep working).
#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .create_table(
                Table::create()
                    .table(RunConfigSettings::Table)
                    .if_not_exists()
                    .col(
                        ColumnDef::new(RunConfigSettings::CommandId)
                            .integer()
                            .not_null()
                            .primary_key(),
                    )
                    .col(
                        ColumnDef::new(RunConfigSettings::Kind)
                            .text()
                            .not_null()
                            .default("shell"),
                    )
                    .col(
                        ColumnDef::new(RunConfigSettings::Args)
                            .text()
                            .not_null()
                            .default(""),
                    )
                    .col(
                        ColumnDef::new(RunConfigSettings::WorkingDir)
                            .text()
                            .not_null()
                            .default(""),
                    )
                    .col(
                        ColumnDef::new(RunConfigSettings::EnvJson)
                            .text()
                            .not_null()
                            .default("[]"),
                    )
                    .col(
                        ColumnDef::new(RunConfigSettings::AllowParallel)
                            .boolean()
                            .not_null()
                            .default(false),
                    )
                    .col(
                        ColumnDef::new(RunConfigSettings::OpenToolWindow)
                            .boolean()
                            .not_null()
                            .default(true),
                    )
                    .col(ColumnDef::new(RunConfigSettings::PackageManager).text().null())
                    .col(ColumnDef::new(RunConfigSettings::PackageJson).text().null())
                    .col(
                        ColumnDef::new(RunConfigSettings::BeforeLaunchJson)
                            .text()
                            .not_null()
                            .default("[]"),
                    )
                    .col(
                        ColumnDef::new(RunConfigSettings::CompoundJson)
                            .text()
                            .not_null()
                            .default(""),
                    )
                    .col(
                        ColumnDef::new(RunConfigSettings::Temporary)
                            .boolean()
                            .not_null()
                            .default(false),
                    )
                    .foreign_key(
                        ForeignKey::create()
                            .name("fk_run_config_settings_command")
                            .from(RunConfigSettings::Table, RunConfigSettings::CommandId)
                            .to(FolderCommand::Table, FolderCommand::Id)
                            .on_delete(ForeignKeyAction::Cascade)
                            .on_update(ForeignKeyAction::Cascade),
                    )
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .drop_table(Table::drop().table(RunConfigSettings::Table).to_owned())
            .await
    }
}

#[derive(DeriveIden)]
enum RunConfigSettings {
    Table,
    CommandId,
    Kind,
    Args,
    WorkingDir,
    EnvJson,
    AllowParallel,
    OpenToolWindow,
    PackageManager,
    PackageJson,
    BeforeLaunchJson,
    CompoundJson,
    Temporary,
}

#[derive(DeriveIden)]
enum FolderCommand {
    Table,
    Id,
}
