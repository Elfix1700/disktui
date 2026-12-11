use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc::UnboundedSender;
use tui_input::backend::crossterm::EventHandler;

use crate::app::{App, AppResult, FocusedBlock, PartitionDialogMode};
use crate::config::Config;
use crate::event::Event;
use crate::notification::{Notification, NotificationLevel};
use crate::operations::HelperConnection;
use crate::protocol::Request;

fn auth_failure_message(output: &str) -> String {
	let user = crate::utils::current_username();
	let lower = output.to_ascii_lowercase();

	if lower.contains("locked") {
		format!(
			"Account '{}' is temporarily locked after failed logins. Wait a few minutes, then try again.",
			user
		)
	} else if lower.contains("no session for cookie") {
		format!(
			"pkexec could not complete authentication for '{}' because polkit lost the session. Try again.",
			user
		)
	} else if lower.contains("not in the sudoers file")
		|| lower.contains("is not allowed to execute")
	{
		format!("User '{}' is not allowed to use sudo.", user)
	} else if output.trim().is_empty() {
		"Authentication could not start. Make sure sudo or polkit is available, then try again."
			.to_string()
	} else {
		format!(
			"Authentication failed. Use the password for user '{}' (your login password).",
			user
		)
	}
}

fn check_operation_in_progress(app: &App, sender: &UnboundedSender<Event>) -> bool {
	if app.operation_in_progress.load(Ordering::Acquire) {
		let _ = Notification::send(
			"Operation already in progress".to_string(),
			NotificationLevel::Warning,
			sender,
		);
		true
	} else {
		false
	}
}

fn spawn_helper_operation(
	app: &mut App,
	sender: &UnboundedSender<Event>,
	request: Request,
) -> bool {
	if check_operation_in_progress(app, sender) {
		return false;
	}

	let Some(helper) = app.helper.clone() else {
		app.auth_dialog = crate::app::AuthDialogState {
			show_dialog: true,
			pending_request: Some(request),
			..Default::default()
		};
		return true;
	};

	app.operation_in_progress.store(true, Ordering::Release);
	let sender_clone = sender.clone();
	let operation_flag = app.operation_in_progress.clone();
	tokio::task::spawn_blocking(move || {
		let _ = helper.request(request, &sender_clone);
		let _ = sender_clone.send(Event::Refresh);
		operation_flag.store(false, Ordering::Release);
	});
	true
}

async fn handle_auth_dialog(
	key_event: KeyEvent,
	app: &mut App,
	sender: UnboundedSender<Event>,
) -> AppResult<()> {
	if key_event.code == KeyCode::Char('c')
		&& key_event.modifiers.contains(KeyModifiers::CONTROL)
	{
		app.quit();
		return Ok(());
	}

	if app.auth_dialog.authenticating {
		return Ok(());
	}

	match key_event.code {
		KeyCode::Esc => {
			app.auth_dialog = crate::app::AuthDialogState::default();
		}
		KeyCode::Enter => {
			let password = app.auth_dialog.input.value().to_string();
			if password.is_empty() {
				let _ = Notification::send(
					"Password cannot be empty".to_string(),
					NotificationLevel::Warning,
					&sender,
				);
				return Ok(());
			}

			let Some(request) = app.auth_dialog.pending_request.clone() else {
				app.auth_dialog = crate::app::AuthDialogState::default();
				return Ok(());
			};

			app.auth_dialog.authenticating = true;
			app.auth_dialog.error = None;
			app.auth_dialog.input = tui_input::Input::default();
			app.operation_in_progress.store(true, Ordering::Release);

			let sender_clone = sender.clone();
			let operation_flag = app.operation_in_progress.clone();
			tokio::task::spawn_blocking(move || {
				match HelperConnection::spawn_with_auth(&password) {
					Ok(helper) => {
						let helper = Arc::new(helper);
						match helper.request(Request::Ping, &sender_clone) {
							Ok(_) => {
								let _ = sender_clone.send(Event::HelperReady(helper.clone()));
								let _ = helper.request(request, &sender_clone);
								let _ = sender_clone.send(Event::Refresh);
							}
							Err(_) => {
								operation_flag.store(false, Ordering::Release);
								let output = helper.auth_output().unwrap_or_default();
								let message = auth_failure_message(&output);
								let _ = sender_clone.send(Event::AuthFailed(message));
								return;
							}
						}
					}
					Err(e) => {
						operation_flag.store(false, Ordering::Release);
						let _ = sender_clone.send(Event::AuthFailed(format!(
							"Failed to start authentication: {}",
							e
						)));
						return;
					}
				}
				operation_flag.store(false, Ordering::Release);
			});
		}
		_ => {
			app.auth_dialog
				.input
				.handle_event(&crossterm::event::Event::Key(key_event));
		}
	}
	Ok(())
}

pub async fn handle_key_events(
    key_event: KeyEvent,
    app: &mut App,
    sender: UnboundedSender<Event>,
    config: Arc<Config>,
) -> AppResult<()> {
    if app.show_help {
        app.show_help = false;
        return Ok(());
    }

    if app.auth_dialog.show_dialog {
        return handle_auth_dialog(key_event, app, sender).await;
    }

    if app.passphrase_dialog.show_dialog {
        return handle_passphrase_dialog(key_event, app, sender).await;
    }

    if app.confirmation_dialog.show_dialog {
        return handle_confirmation_dialog(key_event, app, sender).await;
    }

    if app.format_dialog.show_dialog {
        return handle_format_dialog(key_event, app, sender).await;
    }

    if app.partition_dialog.show_dialog {
        return handle_partition_dialog(key_event, app, sender).await;
    }

    if app.resize_dialog.show_dialog {
        return handle_resize_dialog(key_event, app, sender).await;
    }

    if app.rename_dialog.show_dialog {
        return handle_rename_dialog(key_event, app, sender).await;
    }

    match key_event.code {
        KeyCode::Char('q') | KeyCode::Char('Q') => {
            if app.focused_block == FocusedBlock::DiskInfo {
                app.focused_block = FocusedBlock::Disks;
            } else {
                app.quit();
            }
        }
        KeyCode::Char('c') | KeyCode::Char('C') if key_event.modifiers == KeyModifiers::CONTROL => {
            app.quit();
        }
        KeyCode::Esc => {
            if app.focused_block == FocusedBlock::DiskInfo {
                app.focused_block = FocusedBlock::Disks;
            }
        }
        KeyCode::Char('?') => {
            app.show_help = true;
        }
        KeyCode::Char(c) if c == config.disk.scan => {
            let _ = Notification::send(
                "Scanning for new devices...".to_string(),
                NotificationLevel::Info,
                &sender,
            );
            let _ = sender.send(Event::Refresh);
        }
        KeyCode::Char(c) if c == config.disk.info => {
            if app.focused_block == FocusedBlock::Disks
                || app.focused_block == FocusedBlock::Partitions
            {
                app.focused_block = FocusedBlock::DiskInfo;
            } else if app.focused_block == FocusedBlock::DiskInfo {
                app.focused_block = FocusedBlock::Disks;
            }
        }
        KeyCode::Enter | KeyCode::Tab | KeyCode::BackTab => {
            app.focused_block = match app.focused_block {
                FocusedBlock::Disks => FocusedBlock::Partitions,
                FocusedBlock::Partitions => FocusedBlock::Disks,
                _ => FocusedBlock::Disks,
            };
        }
        KeyCode::Char(c) if c == config.navigation.scroll_down => {
            handle_scroll_down(app);
        }
        KeyCode::Down => {
            handle_scroll_down(app);
        }
        KeyCode::Char(c) if c == config.navigation.scroll_up => {
            handle_scroll_up(app);
        }
        KeyCode::Up => {
            handle_scroll_up(app);
        }
        KeyCode::Char(c) if c == config.disk.format => {
            if (app.focused_block == FocusedBlock::Partitions && app.selected_partition().is_some())
                || (app.focused_block == FocusedBlock::Disks && app.selected_disk().is_some())
            {
                app.format_dialog.show_dialog = true;
                app.format_dialog.type_state.select(Some(0));
            }
        }
        KeyCode::Char('n') | KeyCode::Char('N') => {
            if app.focused_block == FocusedBlock::Disks
                && let Some(disk) = app.selected_disk() {
                    if disk.device.partitions.len() == 1
                        && disk.device.partitions[0].name == disk.device.name
                    {
                        use crate::notification::{Notification, NotificationLevel};
                        let _ = Notification::send(
                            format!(
                                "No partition table on {}. Press 'p' to create one first.",
                                disk.device.name
                            ),
                            NotificationLevel::Error,
                            &sender,
                        );
                    } else {
                        let used_space: u64 = disk.device.partitions.iter().map(|p| p.size).sum();
                        let free_space = disk.device.size.saturating_sub(used_space);
                        if free_space > 0 {
                            app.partition_dialog.show_dialog = true;
                            app.partition_dialog.mode = PartitionDialogMode::CreatePartition;
                            app.partition_dialog.create_step =
                                crate::app::CreatePartitionStep::EnterSize;
                            app.partition_dialog.size_input = tui_input::Input::default();
                            app.partition_dialog.new_partition_fs_state.select(Some(0));
                        }
                    }
                }
        }
        KeyCode::Char(c) if c == config.disk.partition => {
            if app.focused_block == FocusedBlock::Disks && app.selected_disk().is_some() {
                app.partition_dialog.show_dialog = true;
                app.partition_dialog.mode = PartitionDialogMode::SelectTableType;
            }
        }
        KeyCode::Char(c) if c == config.disk.mount => {
            if app.focused_block == FocusedBlock::Partitions
                && let Some(partition) = app.selected_partition() {
                    let device_name = partition.mapper_device.clone().unwrap_or(partition.name.clone());
                    let request = if partition.is_mounted {
                        Request::Unmount { device: device_name }
                    } else {
                        Request::Mount { device: device_name }
                    };
                    spawn_helper_operation(app, &sender, request);
                }
        }
        KeyCode::Char(c) if c == config.disk.delete => {
            use crate::app::ConfirmationOperation;
            use crate::utils::format_bytes;

            if app.focused_block == FocusedBlock::Partitions
                && let Some(partition) = app.selected_partition() {
                    let part_name = partition.name.clone();
                    let part_size = format_bytes(partition.size);
                    let filesystem = partition
                        .filesystem
                        .clone()
                        .unwrap_or_else(|| "none".to_string());
                    let mount_status = if partition.is_mounted {
                        format!(
                            "Yes ({})",
                            partition.mount_point.clone().unwrap_or_default()
                        )
                    } else {
                        "No".to_string()
                    };

                    app.confirmation_dialog = crate::app::ConfirmationDialog {
                        show_dialog: true,
                        title: "Confirm Delete Partition".to_string(),
                        message: "Are you sure you want to delete this partition?".to_string(),
                        details: vec![
                            ("Partition".to_string(), part_name.clone()),
                            ("Size".to_string(), part_size),
                            ("Filesystem".to_string(), filesystem),
                            ("Mounted".to_string(), mount_status),
                        ],
                        selected: 0,
                        operation: ConfirmationOperation::DeletePartition {
                            partition: part_name,
                        },
                    };
                }
        }
        KeyCode::Char(c) if c == config.disk.resize => {
            if app.focused_block == FocusedBlock::Partitions
                && let Some(partition) = app.selected_partition() {
                    if partition.is_mounted {
                        let _ = Notification::send(
                            format!("{} is mounted. Unmount it first (press 'm')", partition.name),
                            NotificationLevel::Warning,
                            &sender,
                        );
                    } else if partition.is_encrypted {
                        let _ = Notification::send(
                            format!("{} is encrypted. Resizing encrypted partitions is not supported due to data corruption risks.", partition.name),
                            NotificationLevel::Error,
                            &sender,
                        );
                    } else {
                        app.resize_dialog.show_dialog = true;
                        app.resize_dialog.size_input = tui_input::Input::default();
                    }
                }
        }
        KeyCode::Char(c) if c == config.disk.rename => {
            if app.focused_block == FocusedBlock::Partitions
                && let Some(partition) = app.selected_partition() {
                    let name = partition.name.clone();
                    let mapper_device = partition.mapper_device.clone();
                    let filesystem = partition.filesystem.clone();
                    let label = partition.label.clone();
                    let is_encrypted = partition.is_encrypted;
                    let is_mounted = partition.is_mounted;

                    open_rename_dialog(
                        app,
                        &sender,
                        name,
                        mapper_device,
                        filesystem,
                        label,
                        is_encrypted,
                        is_mounted,
                    );
                } else if app.focused_block == FocusedBlock::Disks
                    && let Some(disk) = app.selected_disk() {
                        if disk.device.partitions.len() == 1
                            && disk.device.partitions[0].name == disk.device.name
                            && disk.device.partitions[0].filesystem.is_some() {
                                let partition = &disk.device.partitions[0];
                                let name = partition.name.clone();
                                let mapper_device = partition.mapper_device.clone();
                                let filesystem = partition.filesystem.clone();
                                let label = partition.label.clone();
                                let is_encrypted = partition.is_encrypted;
                                let is_mounted = partition.is_mounted;

                                open_rename_dialog(
                                    app,
                                    &sender,
                                    name,
                                    mapper_device,
                                    filesystem,
                                    label,
                                    is_encrypted,
                                    is_mounted,
                                );
                            } else {
                                let _ = Notification::send(
                                    format!(
                                        "{} has a partition table. Press Tab and rename a partition label instead.",
                                        disk.device.name
                                    ),
                                    NotificationLevel::Warning,
                                    &sender,
                                );
                            }
                    }
        }
        KeyCode::Char(c) if c == config.disk.lock => {
            if app.focused_block == FocusedBlock::Partitions
                && let Some(partition) = app.selected_partition()
                    && partition.is_encrypted {
                        if let Some(mapper_name) = &partition.mapper_device {
                            use crate::app::ConfirmationOperation;
                            let part_name = partition.name.clone();
                            let mapper = mapper_name.clone();

                            app.confirmation_dialog = crate::app::ConfirmationDialog {
                                show_dialog: true,
                                title: "Confirm Lock".to_string(),
                                message: format!("Lock encrypted device {}?", part_name),
                                details: vec![
                                    ("Device".to_string(), part_name),
                                    ("Mapper".to_string(), mapper.clone()),
                                ],
                                selected: 0,
                                operation: ConfirmationOperation::LockLuksDevice {
                                    mapper_name: mapper,
                                },
                            };
                        } else {
                            use crate::app::PassphraseOperation;
                            let part_name = partition.name.clone();

                            app.passphrase_dialog.show_dialog = true;
                            app.passphrase_dialog.operation = PassphraseOperation::Unlock;
                            app.passphrase_dialog.target_device = part_name;
                            app.passphrase_dialog.input = tui_input::Input::default();
                            app.passphrase_dialog.confirm_mode = false;
                            app.passphrase_dialog.first_passphrase.clear();
                        }
                    }
        }
        KeyCode::Char(c) if c == config.disk.encrypt => {
            if app.focused_block == FocusedBlock::Partitions
                && let Some(partition) = app.selected_partition()
                    && !partition.is_encrypted {
                        app.format_dialog.show_dialog = true;
                        app.format_dialog.type_state.select(Some(0));
                        app.format_dialog.encrypt_mode = true;
                    }
        }
        _ => {}
    }

    Ok(())
}

async fn handle_format_dialog(
    key_event: KeyEvent,
    app: &mut App,
    _sender: UnboundedSender<Event>,
) -> AppResult<()> {
    match key_event.code {
        KeyCode::Esc => {
            app.format_dialog.show_dialog = false;
        }
        KeyCode::Char('j') | KeyCode::Down => {
            if let Some(i) = app.format_dialog.type_state.selected()
                && i < app.filesystem_types.len() - 1 {
                    app.format_dialog.type_state.select(Some(i + 1));
                }
        }
        KeyCode::Char('k') | KeyCode::Up => {
            if let Some(i) = app.format_dialog.type_state.selected()
                && i > 0 {
                    app.format_dialog.type_state.select(Some(i - 1));
                }
        }
        KeyCode::Enter => {
            use crate::app::ConfirmationOperation;
            use crate::utils::format_bytes;

            if let Some(fs_idx) = app.format_dialog.type_state.selected() {
                let fs_type = app.filesystem_types[fs_idx].clone();

                if app.format_dialog.encrypt_mode {
                    use crate::app::PassphraseOperation;
                    if let Some(partition) = app.selected_partition() {
                        let part_name = partition.name.clone();

                        app.format_dialog.show_dialog = false;
                        app.format_dialog.encrypt_mode = false;

                        app.passphrase_dialog.show_dialog = true;
                        app.passphrase_dialog.operation = PassphraseOperation::Encrypt;
                        app.passphrase_dialog.target_device = part_name;
                        app.passphrase_dialog.input = tui_input::Input::default();
                        app.passphrase_dialog.confirm_mode = false;
                        app.passphrase_dialog.first_passphrase.clear();
                        app.passphrase_dialog.filesystem_type = Some(fs_type);
                    }
                    return Ok(());
                }

                app.format_dialog.show_dialog = false;

                if app.focused_block == FocusedBlock::Partitions {
                    if let Some(partition) = app.selected_partition() {
                        let part_name = partition.name.clone();
                        let device_name = partition.mapper_device.clone().unwrap_or(partition.name.clone());
                        let part_size = format_bytes(partition.size);
                        let current_fs = partition
                            .filesystem
                            .clone()
                            .unwrap_or_else(|| "none".to_string());

                        app.confirmation_dialog = crate::app::ConfirmationDialog {
                            show_dialog: true,
                            title: "Confirm Format Partition".to_string(),
                            message: "Are you sure you want to format this partition?".to_string(),
                            details: vec![
                                ("Partition".to_string(), part_name.clone()),
                                ("Size".to_string(), part_size),
                                ("Current Filesystem".to_string(), current_fs),
                                ("New Filesystem".to_string(), fs_type.to_string()),
                            ],
                            selected: 0,
                            operation: ConfirmationOperation::FormatPartition {
                                partition: device_name,
                                fs_type,
                            },
                        };
                    }
                } else if app.focused_block == FocusedBlock::Disks
                    && let Some(disk) = app.selected_disk() {
                        let disk_name = disk.device.name.clone();
                        let disk_size = format_bytes(disk.device.size);
                        let disk_model = disk
                            .device
                            .model
                            .clone()
                            .unwrap_or_else(|| "N/A".to_string());

                        app.confirmation_dialog = crate::app::ConfirmationDialog {
                            show_dialog: true,
                            title: "Confirm Format Entire Disk".to_string(),
                            message: "Are you sure you want to format this ENTIRE DISK?"
                                .to_string(),
                            details: vec![
                                ("Disk".to_string(), disk_name.clone()),
                                ("Size".to_string(), disk_size),
                                ("Model".to_string(), disk_model),
                                ("New Filesystem".to_string(), fs_type.to_string()),
                            ],
                            selected: 0,
                            operation: ConfirmationOperation::FormatDisk {
                                disk: disk_name,
                                fs_type,
                            },
                        };
                    }
            }
        }
        _ => {}
    }
    Ok(())
}

async fn handle_partition_dialog(
    key_event: KeyEvent,
    app: &mut App,
    _sender: UnboundedSender<Event>,
) -> AppResult<()> {
    use crate::app::{CreatePartitionStep, PartitionDialogMode};

    match key_event.code {
        KeyCode::Esc => {
            app.partition_dialog.show_dialog = false;
        }
        KeyCode::Tab => {
            if app.partition_dialog.mode == PartitionDialogMode::SelectTableType {
                app.partition_dialog.mode = PartitionDialogMode::CreatePartition;
                app.partition_dialog.create_step = CreatePartitionStep::EnterSize;
            }
        }
        KeyCode::Backspace => {
            if app.partition_dialog.mode == PartitionDialogMode::CreatePartition
                && app.partition_dialog.create_step == CreatePartitionStep::SelectFilesystem
            {
                app.partition_dialog.create_step = CreatePartitionStep::EnterSize;
            }
        }
        KeyCode::Char('j') | KeyCode::Down => {
            if app.partition_dialog.mode == PartitionDialogMode::SelectTableType {
                if let Some(i) = app.partition_dialog.table_type_state.selected()
                    && i < app.partition_dialog.table_types.len() - 1 {
                        app.partition_dialog.table_type_state.select(Some(i + 1));
                    }
            } else if app.partition_dialog.create_step == CreatePartitionStep::SelectFilesystem
                && let Some(i) = app.partition_dialog.new_partition_fs_state.selected()
                    && i < app.filesystem_types.len() - 1 {
                        app.partition_dialog
                            .new_partition_fs_state
                            .select(Some(i + 1));
                    }
        }
        KeyCode::Char('k') | KeyCode::Up => {
            if app.partition_dialog.mode == PartitionDialogMode::SelectTableType {
                if let Some(i) = app.partition_dialog.table_type_state.selected()
                    && i > 0 {
                        app.partition_dialog.table_type_state.select(Some(i - 1));
                    }
            } else if app.partition_dialog.create_step == CreatePartitionStep::SelectFilesystem
                && let Some(i) = app.partition_dialog.new_partition_fs_state.selected()
                    && i > 0 {
                        app.partition_dialog
                            .new_partition_fs_state
                            .select(Some(i - 1));
                    }
        }
        KeyCode::Enter => {
            use crate::app::ConfirmationOperation;
            use crate::utils::format_bytes;

            if app.partition_dialog.mode == PartitionDialogMode::SelectTableType {
                if let Some(disk) = app.selected_disk()
                    && let Some(table_idx) = app.partition_dialog.table_type_state.selected() {
                        let disk_name = disk.device.name.clone();
                        let disk_size = format_bytes(disk.device.size);
                        let disk_model = disk
                            .device
                            .model
                            .clone()
                            .unwrap_or_else(|| "N/A".to_string());
                        let table_type = app.partition_dialog.table_types[table_idx].clone();
                        let partitions_count = disk.device.partitions.len();

                        app.partition_dialog.show_dialog = false;

                        app.confirmation_dialog = crate::app::ConfirmationDialog {
                            show_dialog: true,
                            title: "Confirm Create Partition Table".to_string(),
                            message: "This will ERASE ALL DATA and create a new partition table!"
                                .to_string(),
                            details: vec![
                                ("Disk".to_string(), disk_name.clone()),
                                ("Size".to_string(), disk_size),
                                ("Model".to_string(), disk_model),
                                ("Table Type".to_string(), table_type.clone().to_uppercase()),
                                (
                                    "Current Partitions".to_string(),
                                    format!("{} (will be deleted)", partitions_count),
                                ),
                            ],
                            selected: 0,
                            operation: ConfirmationOperation::CreatePartitionTable {
                                disk: disk_name,
                                table_type,
                            },
                        };
                    }
            } else if app.partition_dialog.mode == PartitionDialogMode::CreatePartition {
                if app.partition_dialog.create_step == CreatePartitionStep::EnterSize {
                    app.partition_dialog.create_step = CreatePartitionStep::SelectFilesystem;
                } else if let (Some(disk), Some(fs_idx)) = (
                    app.selected_disk(),
                    app.partition_dialog.new_partition_fs_state.selected(),
                ) {
                    let disk_name = disk.device.name.clone();
                    let disk_size = format_bytes(disk.device.size);
                    let size_str = app.partition_dialog.size_input.value().to_string();
                    let fs_type = app.filesystem_types[fs_idx].clone();

                    let used_space: u64 = disk.device.partitions.iter().map(|p| p.size).sum();
                    let free_space = disk.device.size.saturating_sub(used_space);
                    let free_space_str = format_bytes(free_space);

                    let display_size = if size_str.trim().is_empty() {
                        format!("{} (all available)", free_space_str)
                    } else {
                        size_str.clone()
                    };

                    app.partition_dialog.show_dialog = false;

                    app.confirmation_dialog = crate::app::ConfirmationDialog {
                        show_dialog: true,
                        title: "Confirm Create Partition".to_string(),
                        message: "Create new partition with the following settings?".to_string(),
                        details: vec![
                            ("Disk".to_string(), disk_name.clone()),
                            ("Disk Size".to_string(), disk_size),
                            ("Available Space".to_string(), free_space_str),
                            ("New Partition Size".to_string(), display_size),
                            ("Filesystem".to_string(), fs_type.to_string()),
                        ],
                        selected: 0,
                        operation: ConfirmationOperation::CreatePartition {
                            disk: disk_name,
                            size: size_str,
                            fs_type,
                        },
                    };
                }
            }
        }
        _ => {
            if app.partition_dialog.mode == PartitionDialogMode::CreatePartition
                && app.partition_dialog.create_step == CreatePartitionStep::EnterSize
            {
                app.partition_dialog
                    .size_input
                    .handle_event(&crossterm::event::Event::Key(key_event));
            }
        }
    }
    Ok(())
}

fn handle_scroll_down(app: &mut App) {
    match app.focused_block {
        FocusedBlock::Disks => {
            if !app.disks.is_empty() {
                let i = match app.disks_state.selected() {
                    Some(i) => {
                        if i < app.disks.len() - 1 {
                            i + 1
                        } else {
                            i
                        }
                    }
                    None => 0,
                };
                app.disks_state.select(Some(i));
                if !app.disks[i].device.partitions.is_empty() {
                    app.partitions_state.select(Some(0));
                } else {
                    app.partitions_state.select(None);
                }
            }
        }
        FocusedBlock::Partitions => {
            if let Some(disk) = app.selected_disk()
                && !disk.device.partitions.is_empty() {
                    let i = match app.partitions_state.selected() {
                        Some(i) => {
                            if i < disk.device.partitions.len() - 1 {
                                i + 1
                            } else {
                                i
                            }
                        }
                        None => 0,
                    };
                    app.partitions_state.select(Some(i));
                }
        }
        _ => {}
    }
}

fn handle_scroll_up(app: &mut App) {
    match app.focused_block {
        FocusedBlock::Disks => {
            if !app.disks.is_empty() {
                let i = match app.disks_state.selected() {
                    Some(i) => i.saturating_sub(1),
                    None => 0,
                };
                app.disks_state.select(Some(i));
                if !app.disks[i].device.partitions.is_empty() {
                    app.partitions_state.select(Some(0));
                } else {
                    app.partitions_state.select(None);
                }
            }
        }
        FocusedBlock::Partitions => {
            if let Some(disk) = app.selected_disk()
                && !disk.device.partitions.is_empty() {
                    let i = match app.partitions_state.selected() {
                        Some(i) => i.saturating_sub(1),
                        None => 0,
                    };
                    app.partitions_state.select(Some(i));
                }
        }
        _ => {}
    }
}

async fn handle_confirmation_dialog(
    key_event: KeyEvent,
    app: &mut App,
    sender: UnboundedSender<Event>,
) -> AppResult<()> {
    use crate::app::ConfirmationOperation;

    match key_event.code {
        KeyCode::Esc | KeyCode::Char('q') | KeyCode::Char('Q') => {
            app.confirmation_dialog.show_dialog = false;
            app.confirmation_dialog.operation = ConfirmationOperation::None;
            app.confirmation_dialog.selected = 0;
        }
        KeyCode::Left | KeyCode::Right | KeyCode::Char('h') | KeyCode::Char('l') => {
            app.confirmation_dialog.selected = 1 - app.confirmation_dialog.selected;
        }
        KeyCode::Enter => {
            if app.confirmation_dialog.selected == 1 {
                let operation = app.confirmation_dialog.operation.clone();
                app.confirmation_dialog.show_dialog = false;
                app.confirmation_dialog.operation = ConfirmationOperation::None;
                app.confirmation_dialog.selected = 0;

                let request = match operation {
                    ConfirmationOperation::FormatPartition { partition, fs_type } => {
                        Some(Request::Format {
                            device: partition,
                            fs_type: fs_type.to_string(),
                        })
                    }
                    ConfirmationOperation::FormatDisk { disk, fs_type } => {
                        Some(Request::FormatWholeDisk {
                            disk,
                            fs_type: fs_type.to_string(),
                        })
                    }
                    ConfirmationOperation::DeletePartition { partition } => {
                        Some(Request::DeletePartition { partition })
                    }
                    ConfirmationOperation::CreatePartitionTable { disk, table_type } => {
                        Some(Request::CreatePartitionTable { disk, table_type })
                    }
                    ConfirmationOperation::CreatePartition { disk, size, fs_type } => {
                        Some(Request::CreatePartition {
                            disk,
                            size,
                            fs_type: Some(fs_type.to_string()),
                        })
                    }
                    ConfirmationOperation::ResizePartition { partition, new_size } => {
                        Some(Request::ResizePartition { partition, new_size })
                    }
                    ConfirmationOperation::LockLuksDevice { mapper_name } => {
                        Some(Request::LockLuks { mapper_name })
                    }
                    ConfirmationOperation::EncryptPartition { partition, fs_type } => {
                        let passphrase = app.passphrase_dialog.first_passphrase.clone();
                        app.passphrase_dialog.first_passphrase.clear();
                        app.passphrase_dialog.filesystem_type = None;
                        Some(Request::EncryptAndFormat {
                            partition,
                            passphrase,
                            fs_type: fs_type.to_string(),
                        })
                    }
                    ConfirmationOperation::UnlockLuksDevice { device, mapper_name } => {
                        let passphrase = app.passphrase_dialog.first_passphrase.clone();
                        app.passphrase_dialog.first_passphrase.clear();
                        Some(Request::UnlockLuks {
                            device,
                            passphrase,
                            mapper_name,
                        })
                    }
                    ConfirmationOperation::None => None,
                };
                if let Some(req) = request {
                    spawn_helper_operation(app, &sender, req);
                }
            } else {
                app.confirmation_dialog.show_dialog = false;
                app.confirmation_dialog.operation = ConfirmationOperation::None;
                app.confirmation_dialog.selected = 0;
            }
        }
        _ => {}
    }
    Ok(())
}

async fn handle_resize_dialog(
    key_event: KeyEvent,
    app: &mut App,
    _sender: UnboundedSender<Event>,
) -> AppResult<()> {
    use crate::app::ConfirmationOperation;
    use crate::utils::format_bytes;

    match key_event.code {
        KeyCode::Esc => {
            app.resize_dialog.show_dialog = false;
        }
        KeyCode::Enter => {
            if let Some(partition) = app.selected_partition() {
                let part_name = partition.name.clone();
                let current_size = partition.size;
                let current_size_str = format_bytes(current_size);
                let new_size_str = app.resize_dialog.size_input.value().to_string();

                if new_size_str.trim().is_empty() {
                    return Ok(());
                }

                let filesystem = partition
                    .filesystem
                    .clone()
                    .unwrap_or_else(|| "none".to_string());

                app.resize_dialog.show_dialog = false;

                app.confirmation_dialog = crate::app::ConfirmationDialog {
                    show_dialog: true,
                    title: "Confirm Resize Partition".to_string(),
                    message: "Resize partition and filesystem to new size?".to_string(),
                    details: vec![
                        ("Partition".to_string(), part_name.clone()),
                        ("Current Size".to_string(), current_size_str),
                        ("New Size".to_string(), new_size_str.clone()),
                        ("Filesystem".to_string(), filesystem),
                    ],
                    selected: 0,
                    operation: ConfirmationOperation::ResizePartition {
                        partition: part_name,
                        new_size: new_size_str,
                    },
                };
            }
        }
        _ => {
            app.resize_dialog
                .size_input
                .handle_event(&crossterm::event::Event::Key(key_event));
        }
    }
    Ok(())
}

fn fs_requires_unmount(fs: Option<&str>) -> bool {
    !matches!(
        fs,
        Some("ext2") | Some("ext3") | Some("ext4") | Some("btrfs")
    )
}

#[allow(clippy::too_many_arguments)]
fn open_rename_dialog(
    app: &mut App,
    sender: &UnboundedSender<Event>,
    name: String,
    mapper_device: Option<String>,
    filesystem: Option<String>,
    label: Option<String>,
    is_encrypted: bool,
    is_mounted: bool,
) {
    if is_encrypted && mapper_device.is_none() {
        let _ = Notification::send(
            format!(
                "{} is encrypted and locked. Unlock it first (press 'l').",
                name
            ),
            NotificationLevel::Error,
            sender,
        );
        return;
    }

    if !is_encrypted && filesystem.is_none() {
        let _ = Notification::send(
            format!("No filesystem on {}. Format it first (press 'f').", name),
            NotificationLevel::Error,
            sender,
        );
        return;
    }

    let luks_unlocked = is_encrypted && mapper_device.is_some();

    if is_mounted && !luks_unlocked && fs_requires_unmount(filesystem.as_deref()) {
        let _ = Notification::send(
            format!("{} is mounted. Unmount it first (press 'm')", name),
            NotificationLevel::Warning,
            sender,
        );
        return;
    }

    let target_device = mapper_device.unwrap_or(name);
    app.rename_dialog = crate::app::RenameDialogState {
        show_dialog: true,
        input: tui_input::Input::new(label.clone().unwrap_or_default()),
        target_device,
        filesystem: if luks_unlocked { None } else { filesystem },
        current_label: label,
    };
}

fn validate_label(label: &str, fs: Option<&str>) -> Result<(), String> {
    if label.is_empty() {
        return Ok(());
    }

    let fs_name = fs.unwrap_or("filesystem");

    if label.chars().any(|c| c.is_control()) || label.contains('/') {
        return Err(format!(
            "Label contains invalid characters for {}.",
            fs_name
        ));
    }

    match fs {
        Some("ext2") | Some("ext3") | Some("ext4") => {
            if label.len() > 16 {
                return Err(format!(
                    "Label too long for {}: maximum 16 bytes.",
                    fs_name
                ));
            }
        }
        Some("vfat") | Some("fat32") => {
            if label.len() > 11 {
                return Err(format!(
                    "Label too long for {}: maximum 11 bytes.",
                    fs_name
                ));
            }
            if !label.chars().all(|c| (' '..='~').contains(&c))
                || label.chars().any(|c| "\"*,:;<>?\\|".contains(c))
            {
                return Err(format!(
                    "Label contains invalid characters for {}.",
                    fs_name
                ));
            }
        }
        Some("exfat") => {
            if label.encode_utf16().count() > 15 {
                return Err(format!(
                    "Label too long for {}: maximum 15 characters.",
                    fs_name
                ));
            }
            if label.chars().any(|c| "\"*/:<>?\\|".contains(c)) {
                return Err(format!(
                    "Label contains invalid characters for {}.",
                    fs_name
                ));
            }
        }
        Some("ntfs") => {
            if label.encode_utf16().count() > 128 {
                return Err(format!(
                    "Label too long for {}: maximum 128 characters.",
                    fs_name
                ));
            }
        }
        Some("btrfs") => {
            if label.len() > 255 {
                return Err(format!(
                    "Label too long for {}: maximum 255 bytes.",
                    fs_name
                ));
            }
        }
        Some("xfs") => {
            if label.chars().count() > 12 {
                return Err(format!(
                    "Label too long for {}: maximum 12 characters.",
                    fs_name
                ));
            }
            if label.contains(' ') {
                return Err(format!(
                    "Label contains invalid characters for {}.",
                    fs_name
                ));
            }
        }
        Some("swap") if label.len() > 15 => {
            return Err(format!(
                "Label too long for {}: maximum 15 bytes.",
                fs_name
            ));
        }
        _ => {}
    }

    Ok(())
}

async fn handle_rename_dialog(
    key_event: KeyEvent,
    app: &mut App,
    sender: UnboundedSender<Event>,
) -> AppResult<()> {
    match key_event.code {
        KeyCode::Esc => {
            app.rename_dialog = crate::app::RenameDialogState::default();
        }
        KeyCode::Enter => {
            let label = app.rename_dialog.input.value().trim().to_string();
            let filesystem = app.rename_dialog.filesystem.clone();

            if let Err(message) = validate_label(&label, filesystem.as_deref()) {
                let _ = Notification::send(message, NotificationLevel::Error, &sender);
                return Ok(());
            }

            let device = app.rename_dialog.target_device.clone();
            app.rename_dialog = crate::app::RenameDialogState::default();
            spawn_helper_operation(app, &sender, Request::RenameLabel { device, label });
        }
        _ => {
            app.rename_dialog
                .input
                .handle_event(&crossterm::event::Event::Key(key_event));
        }
    }
    Ok(())
}

async fn handle_passphrase_dialog(
    key_event: KeyEvent,
    app: &mut App,
    sender: UnboundedSender<Event>,
) -> AppResult<()> {
    use crate::app::PassphraseOperation;

    match key_event.code {
        KeyCode::Esc => {
            app.passphrase_dialog.show_dialog = false;
            app.passphrase_dialog.input = tui_input::Input::default();
            app.passphrase_dialog.first_passphrase.clear();
            app.passphrase_dialog.confirm_mode = false;
        }
        KeyCode::Enter => {
            let passphrase = app.passphrase_dialog.input.value().to_string();

            match app.passphrase_dialog.operation {
                PassphraseOperation::Unlock => {
                    if passphrase.is_empty() {
                        let _ = Notification::send(
                            "Passphrase cannot be empty".to_string(),
                            NotificationLevel::Error,
                            &sender,
                        );
                        return Ok(());
                    }

                    let device = app.passphrase_dialog.target_device.clone();
                    let mapper_name = format!("luks-{}", device);

                    app.passphrase_dialog.show_dialog = false;
                    app.passphrase_dialog.input = tui_input::Input::default();

                    let request = Request::UnlockLuks { device, passphrase, mapper_name };
                    spawn_helper_operation(app, &sender, request);
                }
                PassphraseOperation::Encrypt | PassphraseOperation::EncryptConfirm => {
                    if passphrase.is_empty() {
                        let _ = Notification::send(
                            "Passphrase cannot be empty".to_string(),
                            NotificationLevel::Error,
                            &sender,
                        );
                        return Ok(());
                    }

                    if !app.passphrase_dialog.confirm_mode {
                        app.passphrase_dialog.first_passphrase = passphrase;
                        app.passphrase_dialog.input = tui_input::Input::default();
                        app.passphrase_dialog.operation = PassphraseOperation::EncryptConfirm;
                        app.passphrase_dialog.confirm_mode = true;
                    } else {
                        if passphrase != app.passphrase_dialog.first_passphrase {
                            let _ = Notification::send(
                                "Passphrases do not match".to_string(),
                                NotificationLevel::Error,
                                &sender,
                            );
                            app.passphrase_dialog.input = tui_input::Input::default();
                            app.passphrase_dialog.first_passphrase.clear();
                            app.passphrase_dialog.operation = PassphraseOperation::Encrypt;
                            app.passphrase_dialog.confirm_mode = false;
                            return Ok(());
                        }

                        use crate::app::ConfirmationOperation;
                        let device = app.passphrase_dialog.target_device.clone();
                        let fs_type = app.passphrase_dialog.filesystem_type.clone().unwrap_or(crate::operations::FilesystemType::Ext4);

                        app.passphrase_dialog.show_dialog = false;
                        app.passphrase_dialog.input = tui_input::Input::default();
                        app.passphrase_dialog.confirm_mode = false;

                        app.confirmation_dialog = crate::app::ConfirmationDialog {
                            show_dialog: true,
                            title: "Confirm Encrypt Partition".to_string(),
                            message: "⚠ WARNING: All data will be lost! ⚠\nEncrypt this partition with LUKS2?".to_string(),
                            details: vec![
                                ("Partition".to_string(), device.clone()),
                                ("Encryption".to_string(), "LUKS2".to_string()),
                                ("Filesystem".to_string(), fs_type.to_string()),
                            ],
                            selected: 0,
                            operation: ConfirmationOperation::EncryptPartition {
                                partition: device,
                                fs_type,
                            },
                        };
                    }
                }
            }
        }
        _ => {
            app.passphrase_dialog
                .input
                .handle_event(&crossterm::event::Event::Key(key_event));
        }
    }

    Ok(())
}
