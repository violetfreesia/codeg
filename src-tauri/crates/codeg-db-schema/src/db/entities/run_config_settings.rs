use sea_orm::entity::prelude::*;

#[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
#[sea_orm(table_name = "run_config_settings")]
pub struct Model {
    #[sea_orm(primary_key, auto_increment = false)]
    pub command_id: i32,
    pub kind: String,
    pub args: String,
    pub working_dir: String,
    pub env_json: String,
    pub allow_parallel: bool,
    pub open_tool_window: bool,
    pub package_manager: Option<String>,
    pub package_json: Option<String>,
    pub before_launch_json: String,
    pub compound_json: String,
    pub temporary: bool,
}

#[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
pub enum Relation {
    #[sea_orm(
        belongs_to = "super::folder_command::Entity",
        from = "Column::CommandId",
        to = "super::folder_command::Column::Id"
    )]
    FolderCommand,
}

impl Related<super::folder_command::Entity> for Entity {
    fn to() -> RelationDef {
        Relation::FolderCommand.def()
    }
}

impl ActiveModelBehavior for ActiveModel {}
