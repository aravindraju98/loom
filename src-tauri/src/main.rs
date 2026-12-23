#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agent;
mod agentruns;
mod batch;
mod bgtasks;
mod browser;
mod checkpoint;
mod codemap;
mod context;
mod engine;
mod eval;
mod frames;
mod fsx;
mod gguf;
mod hf;
mod kvdisk;
mod log;
mod mcp;
mod models;
mod platform;
mod playwright;
mod policy;
mod polystore;
mod polyvision;
mod procjob;
mod runtimes;
mod sandbox;
mod shellview;
mod shots;
mod skills;
mod slotcache;
mod store;
mod sysmem;
mod term;
mod textfile;
mod themes;
mod toolparse;
mod tools;
mod trace;
mod util;
mod verify;
mod web;
mod winfx;
mod wrapup;

use std::sync::Arc;
use tauri::{Manager, RunEvent};

fn main() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .manage(engine::Engine::default())
        .manage(Arc::new(mcp::Mcp::default()))
        .manage(agent::Agent::default())
        .manage(hf::Hf::default())
        .manage(runtimes::Runtimes::default())
        .manage(polystore::PolyStore::default())
        .invoke_handler(tauri::generate_handler![
            store::settings_get,
            store::settings_set,
            store::settings_patch,
            store::chat_list,
            store::chat_load,
            store::chat_search,
            store::chat_save,
            store::chat_delete,
            store::chat_rename,
            store::save_text_file,
            models::models_scan,
            engine::engine_status,
            engine::engine_log,
            engine::engine_load,
            engine::engine_unload,
            sysmem::mem_info,
            sandbox::sandbox_capabilities,
            web::web_test,
            bgtasks::bg_list,
            bgtasks::bg_stop,
            bgtasks::bg_take,
            runtimes::llama_latest,
            runtimes::llama_builds,
            runtimes::llama_install,
            runtimes::llama_remove,
            runtimes::llama_version,
            runtimes::polystrata_latest,
            runtimes::polystrata_installs,
            runtimes::polystrata_update,
            runtimes::polystrata_install,
            runtimes::poly_inspect,
            runtimes::poly_vision_support,
            polyvision::poly_vision_plan,
            polyvision::poly_add_vision,
            runtimes::poly_custom_setup,
            kvdisk::kv_disk_info,
            kvdisk::kv_disk_clear,
            slotcache::kv_chat_clear,
            slotcache::kv_chat_saved,
            codemap::code_defs,
            codemap::code_refs,
            agentruns::agent_runs,
            agentruns::agent_run_output,
            agentruns::agent_run_stop,
            term::term_open,
            term::term_write,
            term::term_kill,
            runtimes::runtime_cancel,
            polystore::poly_catalog,
            polystore::poly_install_plan,
            polystore::poly_install_start,
            polystore::poly_install_status,
            polystore::poly_install_cancel,
            polystore::poly_engine_repair,
            winfx::window_glass,
            engine::provider_models,
            hf::hf_search,
            hf::hf_browse,
            hf::hf_files,
            hf::hf_download,
            hf::hf_cancel,
            agent::agent_run,
            agent::agent_cancel,
            agent::agent_nudge,
            agent::permission_reply,
            checkpoint::checkpoint_plan,
            checkpoint::checkpoint_restore,
            checkpoint::checkpoint_undo,
            checkpoint::checkpoint_diff,
            checkpoint::checkpoint_touched,
            checkpoint::checkpoint_file_base,
            checkpoint::checkpoint_revert_file,
            log::logs_tail,
            log::logs_clear,
            log::logs_export,
            log::logs_open_dir,
            eval::eval_list,
            eval::eval_run,
            eval::eval_cancel,
            eval::eval_results,
            trace::trace_list,
            trace::trace_get,
            mcp::mcp_status,
            mcp::mcp_get_config,
            mcp::mcp_save_config,
            mcp::mcp_reload,
            mcp::mcp_stop,
            agent::ask_reply,
            playwright::playwright_preset,
            fsx::fs_list,
            fsx::fs_find,
            skills::skills_list,
            skills::skill_install,
            skills::skill_remove,
            skills::skill_reveal,
            themes::theme_catalog,
            themes::theme_download,
            fsx::fs_read,
            fsx::fs_reveal,
            fsx::fs_open,
            fsx::fs_save,
            fsx::fs_create,
            fsx::fs_rename,
            fsx::fs_delete,
            fsx::fs_watch,
            fsx::open_url,
        ])
        .setup(|app| {
            log::init(app.handle().clone());
            bgtasks::init(app.handle().clone());
            // chats kept in the app's data folder move into the .harness folder of the project they were about
            std::thread::spawn(store::place_chats);
            agentruns::init(app.handle().clone());
            log::info("app", &format!("Harness {} started", env!("CARGO_PKG_VERSION")));
            // panics in background tasks would otherwise vanish in a windowed release build
            let prev = std::panic::take_hook();
            std::panic::set_hook(Box::new(move |info| {
                log::error("app", &format!("internal error: {info}"));
                prev(info);
            }));
            let handle = app.handle().clone();
            let mcp = app.state::<Arc<mcp::Mcp>>().inner().clone();
            mcp::spawn_idle_sweeper(mcp.clone());
            tauri::async_runtime::spawn(async move {
                mcp.reload(handle).await;
            });
            // pictures a browser tool returned: kept a week, then removed
            std::thread::spawn(|| {
                let projects = store::known_projects();
                shots::sweep(7, &projects);
                playwright::sweep_output(7, &projects);
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building harness");

    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            // the chat the engine holds is saved when due before the engine ends (bounded: closing never hangs long)
            tauri::async_runtime::block_on(slotcache::flush(std::time::Duration::from_secs(30)));
            handle.state::<engine::Engine>().kill_blocking();
            handle.state::<Arc<mcp::Mcp>>().kill_blocking();
        }
    });
}
