use sea_orm_migration::prelude::*;

pub struct Migrator;
#[async_trait::async_trait]
impl MigratorTrait for Migrator {
    fn migrations() -> Vec<Box<dyn MigrationTrait>> {
        vec![Box::new(Initial)]
    }
}

#[derive(DeriveMigrationName)]
struct Initial;

#[async_trait::async_trait]
impl MigrationTrait for Initial {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        use paste::Column as Col;
        use sea_orm::sea_query::ExprTrait;

        let schema = sea_orm::Schema::new(manager.get_database_backend());
        let mut pastes = schema.create_table_from_entity(paste::Entity);
        for key in [Col::Digest, Col::Long, Col::Short, Col::Label] {
            pastes.index(Index::create().unique().col(Col::Namespace).col(key));
        }
        pastes
            .check(Expr::col(Col::Expires).gt(Expr::col(Col::Created)))
            .check(
                Expr::col(Col::Expires)
                    .lte(Expr::col(Col::Created).add(crate::input::LIFETIME * 1000)),
            )
            .check(
                Expr::col(Col::Blob)
                    .is_null()
                    .ne(Expr::col(Col::Content).is_null()),
            );
        for mut table in [
            schema.create_table_from_entity(namespace::Entity),
            schema.create_table_from_entity(garbage::Entity),
            pastes,
        ] {
            manager
                .create_table(table.if_not_exists().to_owned())
                .await?;
        }
        for mut index in schema.create_index_from_entity(paste::Entity) {
            manager
                .create_index(index.if_not_exists().to_owned())
                .await?;
        }
        Ok(())
    }
}

pub mod paste {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "paste")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub id: String,
        pub namespace: String,
        pub digest: String,
        pub long: String,
        pub short: Option<String>,
        pub label: Option<String>,
        pub private: bool,
        pub redirect: bool,
        pub created: i64,
        #[sea_orm(indexed)]
        pub expires: i64,
        pub size: i64,
        pub filename: String,
        pub headers: String,
        pub content: Option<Vec<u8>>,
        #[sea_orm(unique)]
        pub blob: Option<String>,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub mod namespace {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "namespace")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub name: String,
        #[sea_orm(unique)]
        pub secret: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}

pub mod garbage {
    use sea_orm::entity::prelude::*;

    #[derive(Clone, Debug, PartialEq, DeriveEntityModel)]
    #[sea_orm(table_name = "garbage")]
    pub struct Model {
        #[sea_orm(primary_key, auto_increment = false)]
        pub name: String,
    }

    #[derive(Copy, Clone, Debug, EnumIter, DeriveRelation)]
    pub enum Relation {}
    impl ActiveModelBehavior for ActiveModel {}
}
