#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod chat;
mod closing;
mod credential;
mod deck;
mod digest;
mod evidence;
mod export;
mod feedback;
mod folder;
mod guard;
mod make;
mod memory;
mod moving;
mod past;
mod read;
mod readable;
mod session;
mod setup;
mod slidev;
mod source;
mod store;
mod update;
mod usage;
mod workspace;

#[global_allocator]
static MEMORY: read::Capped = read::Capped;

fn main() {
    read::run_if_apart();
    let builder = tauri::Builder::default();
    // 창이 둘이면 서로의 보드 파일을 덮어쓴다. macOS는 Finder가 막아 준다.
    #[cfg(windows)]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _, _| {
        use tauri::Manager;
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.unminimize();
            let _ = window.set_focus();
        }
    }));
    #[cfg(target_os = "macos")]
    let builder = builder.menu(mac_menu).on_menu_event(|app, event| {
        if event.id() == "manual" {
            let _ = feedback::open_manual();
        } else if event.id() == "quit" && !closing::ask(app) {
            app.exit(0);
        }
    });
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(export::Picked::default())
        .manage(source::Fresh::default())
        .manage(source::Bundle::default())
        .manage(session::Sessions::default())
        .manage(feedback::Feedback::default())
        .manage(deck::Planned::default())
        .manage(workspace::Chosen::default())
        .manage(update::Found::default())
        .manage(closing::Closing::default())
        .setup(|app| {
            // 더하지 못해도 앱은 앞 버전처럼 쓸 수 있다.
            if let Err(why) = closing::watch_system(app.handle()) {
                eprintln!("종료할 때 묻지 못합니다. {why}");
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            use tauri::Manager;
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                if closing::ask(window.app_handle()) {
                    api.prevent_close();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            store::move_old_board,
            workspace::list_topics,
            workspace::check_topic,
            workspace::find_topics,
            workspace::pick_parent,
            workspace::pick_workspace,
            workspace::start_here,
            workspace::open_here,
            workspace::create_topic,
            workspace::find_workspace,
            workspace::forget_topic,
            workspace::load_topic,
            workspace::load_turns,
            workspace::save_topic,
            workspace::topic_changed,
            workspace::drop_rescue,
            workspace::save_typing,
            workspace::load_pastes,
            moving::old_topics,
            moving::copy_old_topic,
            moving::save_as_old,
            store::load_settings,
            store::save_settings,
            setup::installed_ais,
            setup::install_ai,
            setup::claude_login,
            setup::open_ai_page,
            ai::codex_login,
            ai::codex_logout,
            ai::ask_ai,
            ai::ask_talk,
            ai::stop_ai,
            past::find_past,
            past::stop_past,
            session::list_sessions,
            session::stop_sessions,
            memory::load_memory,
            memory::save_memory,
            memory::remember,
            digest::plan_digest,
            digest::run_digest,
            digest::save_digest,
            digest::list_digests,
            digest::imagine,
            export::pick_export,
            export::write_export,
            export::write_talk,
            feedback::open_feedback,
            feedback::save_feedback,
            feedback::feedback_login,
            feedback::send_feedback,
            feedback::cancel_feedback,
            feedback::sign_out_feedback,
            feedback::open_feedback_page,
            feedback::open_manual,
            folder::pick_folder,
            folder::list_folders,
            folder::scan_folder,
            folder::forget_folder,
            folder::read_folder_file,
            folder::search_folder,
            deck::plan_deck,
            deck::continue_deck,
            deck::split_deck,
            make::make_draft,
            make::list_drafts,
            make::save_draft,
            make::delete_draft,
            source::pick_source,
            source::pick_chat,
            source::read_chat,
            source::read_session,
            source::paste_chat,
            source::fetch_source,
            source::paste_source,
            source::reread_source,
            source::list_sources,
            source::load_source,
            source::use_source,
            source::save_source,
            source::delete_source,
            source::hide_in,
            source::allow_sources,
            source::related_pieces,
            usage::read_usage,
            update::check_update,
            update::download_update,
            update::install_update,
            update::open_update_page,
            closing::watch_close,
            closing::answer_close,
        ])
        .build(tauri::generate_context!())
        .expect("앱을 시작하지 못함")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                readable::flush(app);
                ai::stop_all();
            }
        });
}

/// 기본 메뉴에서 실행 취소만 뺀다. 메뉴에 있으면 ⌘Z가 화면에 닿지 않아 보드를 되돌릴 수 없다.
#[cfg(target_os = "macos")]
fn mac_menu(app: &tauri::AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
    let main = SubmenuBuilder::new(app, "Hossam Idea Board")
        .about(None)
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        // 기본 종료 항목은 화면에 묻지 않고 바로 끝낸다.
        .item(&MenuItemBuilder::with_id("quit", "Hossam Idea Board 종료").accelerator("Cmd+Q").build(app)?)
        .build()?;
    let edit = SubmenuBuilder::new(app, "편집")
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let window = SubmenuBuilder::new(app, "윈도우")
        .minimize()
        .fullscreen()
        .close_window()
        .build()?;
    let help = SubmenuBuilder::new(app, "도움말").text("manual", "사용법").build()?;
    MenuBuilder::new(app).items(&[&main, &edit, &window, &help]).build()
}
