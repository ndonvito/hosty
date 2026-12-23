//! Preview deployments: a temporary copy of an app for each pull request. Only
//! branches of the same repository get one, because a preview runs with the
//! app's variables.
use crate::{
    Ctx, crypto,
    db::{self, now},
    deploy::{self, App},
    git::Pull,
};
use anyhow::Result;
use rusqlite::{OptionalExtension, params};

const MAX: i64 = 5;

pub async fn handle(ctx: &Ctx, app: &App, pr: &Pull) -> Result<()> {
    let (parent, number) = (app.id.clone(), pr.number);
    let there: Option<App> = ctx.db.read(move |c| Ok(c.query_row("SELECT * FROM apps WHERE parent_id=? AND pr=?", params![parent, number], App::from_row).optional()?)).await?;
    if !pr.open {
        if let Some(p) = there {
            deploy::delete(ctx, &p, true).await?;
        }
        return Ok(());
    }
    crate::git::check_branch(&pr.branch)?;
    let id = match there {
        Some(p) => {
            // The parent may have changed since; follow it.
            update(ctx, app, &p.id, &pr.branch).await?;
            p.id
        }
        None if pr.base == app.branch => match create(ctx, app, pr).await? {
            Some(id) => id,
            None => {
                tracing::warn!("{} has {MAX} previews already, so pull request {number} gets none", app.slug);
                return Ok(());
            }
        },
        None => return Ok(()),
    };
    deploy::refresh_routes(ctx).await?;
    deploy::enqueue(ctx, &id, "pull request", None).await?;
    Ok(())
}

async fn create(ctx: &Ctx, app: &App, pr: &Pull) -> Result<Option<String>> {
    let id = crypto::id();
    let slug = format!("{}-pr-{}", app.slug, pr.number);
    let host = ctx.cfg.default_host(&slug);
    let name: String = format!("{} #{}", app.name.chars().take(50).collect::<String>(), pr.number);
    let (i, parent, number, branch) = (id.clone(), app.id.clone(), pr.number, pr.branch.clone());
    let made = ctx
        .db
        .write(move |c| {
            let n: i64 = c.query_row("SELECT count(*) FROM apps WHERE parent_id=?", [&parent], |r| r.get(0))?;
            if n >= MAX {
                return Ok(false);
            }
            c.execute(
                "INSERT INTO apps(id,project_id,name,slug,source_kind,branch,auto_deploy,offline_copy,parent_id,pr,webhook_secret,created_at)
                 SELECT ?1,project_id,?2,?3,'git',?4,0,0,id,?5,?6,?7 FROM apps WHERE id=?8",
                params![i, name, slug, branch, number, crypto::token(), now(), parent],
            )?;
            c.execute("INSERT INTO domains(id,app_id,host,https,created_at) VALUES (?,?,?,0,?)", params![crypto::id(), i, host, now()])?;
            Ok(true)
        })
        .await?;
    if !made {
        return Ok(None);
    }
    update(ctx, app, &id, &pr.branch).await?;
    Ok(Some(id))
}

/// Copies the parent's settings and variables, but not its volumes: a preview
/// starts without data.
async fn update(ctx: &Ctx, app: &App, id: &str, branch: &str) -> Result<()> {
    let env: Vec<_> = deploy::env(ctx, &app.id).await?.into_iter().map(|(k, v)| (ctx.crypto.encrypt(&format!("env:{id}:{k}"), &v), k)).collect();
    let (id, parent, branch) = (id.to_owned(), app.id.clone(), branch.to_owned());
    ctx.db
        .write(move |c| {
            c.execute(
                "UPDATE apps SET (repo_url,repo_id,source_id,build_type,root_dir,dockerfile,static_dir,build_cmd,start_cmd,port,health_path,health_timeout,cpu_limit,mem_limit_mb,shield)
                 =(SELECT repo_url,repo_id,source_id,build_type,root_dir,dockerfile,static_dir,build_cmd,start_cmd,port,health_path,health_timeout,cpu_limit,mem_limit_mb,shield
                 FROM apps WHERE id=?1),branch=?2 WHERE id=?3",
                params![parent, branch, id],
            )?;
            c.execute("DELETE FROM env_vars WHERE app_id=?", [&id])?;
            for (v, k) in env {
                c.execute("INSERT INTO env_vars VALUES (?,?,?)", params![id, k, v])?;
            }
            Ok(())
        })
        .await
}
/// Previews of an app whose previews were turned off.
pub async fn remove_all(ctx: &Ctx, app: &str) -> Result<()> {
    let a = app.to_owned();
    for p in ctx.db.read(move |c| db::rows(c, "SELECT * FROM apps WHERE parent_id=?", [a], App::from_row)).await? {
        deploy::delete(ctx, &p, true).await?;
    }
    Ok(())
}
