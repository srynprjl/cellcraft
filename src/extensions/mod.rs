//! A small command registry: one place that names every user-visible command.
//!
//! Menus, toolbar tooltips and the keyboard handler all read from this table, so a command's
//! label, shortcut hint and behaviour cannot drift apart. Plugins added later register their own
//! [`Command`]s here instead of editing the workspace.

use std::path::PathBuf;

use crate::core::cell::CellId;

/// Everything the user can ask CellCraft to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    // File
    NewNotebook,
    OpenNotebook,
    /// Open a directory: the file browser, and the `.venv` the notebooks in it run with.
    OpenFolder,
    OpenPath(PathBuf),
    Save,
    SaveAs,
    CloseTab,
    Quit,
    // Edit
    UndoDeleteCell,
    CopyCell,
    CutCell,
    PasteCell,
    DuplicateCell,
    // Cell
    RunCell,
    RunCellAndAdvance,
    RunCellAndInsertBelow,
    RunAll,
    InsertAbove,
    InsertBelow,
    /// Insert a Markdown cell below the active one, ready to type into.
    InsertTextBelow,
    DeleteCell,
    ToCode,
    ToMarkdown,
    ToRaw,
    ClearCellOutputs,
    /// Stop waiting for the cell that has gone quiet.
    CancelStalledCell(CellId),
    ClearAllOutputs,
    MoveCellUp,
    MoveCellDown,
    ToggleCellOutput,
    // Kernel
    InterruptKernel,
    RestartKernel,
    ShutdownKernel,
    InstallKernel,
    /// `pip install` extra packages into CellCraft's managed virtualenv.
    InstallPackages,
    /// `pip install` one package, named by a cell that failed to import it.
    InstallPackage(String),
    RefreshKernels,
    // View / navigation
    Preferences,
    ToggleSidebar,
    CycleTheme,
    EnterEditMode,
    ExitEditMode,
    SelectPreviousCell,
    SelectNextCell,
    RefreshFiles,
    // Help
    About,
}

/// Menu a command belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    File,
    Edit,
    Cell,
    Kernel,
    View,
    Help,
}

impl Section {
    pub const ALL: [Self; 6] = [
        Self::File,
        Self::Edit,
        Self::Cell,
        Self::Kernel,
        Self::View,
        Self::Help,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::File => "File",
            Self::Edit => "Edit",
            Self::Cell => "Cell",
            Self::Kernel => "Kernel",
            Self::View => "View",
            Self::Help => "Help",
        }
    }
}

/// One command entry.
#[derive(Debug, Clone)]
pub struct Command {
    pub id: &'static str,
    pub label: &'static str,
    /// Human-readable shortcut hint, also used for tooltips. Empty when there is none.
    pub shortcut: &'static str,
    pub section: Section,
    pub action: Action,
    /// Draw a separator above this entry in menus.
    pub separator_before: bool,
}

/// The application's command table.
pub struct CommandRegistry {
    commands: Vec<Command>,
}

impl CommandRegistry {
    pub fn standard() -> Self {
        Self {
            commands: standard_commands(),
        }
    }

    pub fn all(&self) -> &[Command] {
        &self.commands
    }

    pub fn in_section(&self, section: Section) -> impl Iterator<Item = &Command> + '_ {
        self.commands
            .iter()
            .filter(move |command| command.section == section)
    }

    pub fn get(&self, id: &str) -> Option<&Command> {
        self.commands.iter().find(|command| command.id == id)
    }

    pub fn label(&self, id: &str) -> &'static str {
        self.get(id).map(|command| command.label).unwrap_or("Command")
    }
}

fn command(
    id: &'static str,
    label: &'static str,
    shortcut: &'static str,
    section: Section,
    action: Action,
) -> Command {
    Command {
        id,
        label,
        shortcut,
        section,
        action,
        separator_before: false,
    }
}

fn standard_commands() -> Vec<Command> {
    use Action as A;
    use Section as S;
    vec![
        command("file.new", "New Notebook", "Ctrl+N", S::File, A::NewNotebook),
        command("file.open", "Open Notebook…", "Ctrl+O", S::File, A::OpenNotebook),
        command("file.open_folder", "Open Folder…", "Ctrl+Shift+O", S::File, A::OpenFolder),
        command("file.save", "Save", "Ctrl+S", S::File, A::Save),
        command("file.save_as", "Save As…", "Ctrl+Shift+S", S::File, A::SaveAs),
        command("file.close_tab", "Close Notebook", "Ctrl+W", S::File, A::CloseTab),
        Command {
            separator_before: true,
            ..command("file.quit", "Quit CellCraft", "Ctrl+Q", S::File, A::Quit)
        },
        command("edit.undo_delete", "Undo Cell Deletion", "Z", S::Edit, A::UndoDeleteCell),
        Command {
            separator_before: true,
            ..command("edit.cut", "Cut Cell", "X", S::Edit, A::CutCell)
        },
        command("edit.copy", "Copy Cell", "C", S::Edit, A::CopyCell),
        command("edit.paste", "Paste Cell", "V", S::Edit, A::PasteCell),
        command("edit.duplicate", "Duplicate Cell", "Ctrl+D", S::Edit, A::DuplicateCell),
        command(
            "cell.run",
            "Run Cell",
            "Ctrl+Enter",
            S::Cell,
            A::RunCell,
        ),
        command(
            "cell.run_next",
            "Run Cell and Select Below",
            "Shift+Enter",
            S::Cell,
            A::RunCellAndAdvance,
        ),
        command(
            "cell.run_insert",
            "Run Cell and Insert Below",
            "Alt+Enter",
            S::Cell,
            A::RunCellAndInsertBelow,
        ),
        command("cell.run_all", "Run All Cells", "Ctrl+Shift+Enter", S::Cell, A::RunAll),
        Command {
            separator_before: true,
            ..command("cell.insert_above", "Insert Cell Above", "A", S::Cell, A::InsertAbove)
        },
        command("cell.insert_below", "Insert Cell Below", "B", S::Cell, A::InsertBelow),
        command(
            "cell.insert_text_below",
            "Insert Text Cell Below",
            "",
            S::Cell,
            A::InsertTextBelow,
        ),
        command("cell.delete", "Delete Cell", "DD", S::Cell, A::DeleteCell),
        Command {
            separator_before: true,
            ..command("cell.to_code", "Change to Code", "Y", S::Cell, A::ToCode)
        },
        command("cell.to_markdown", "Change to Markdown", "M", S::Cell, A::ToMarkdown),
        command("cell.to_raw", "Change to Raw", "R", S::Cell, A::ToRaw),
        Command {
            separator_before: true,
            ..command("cell.clear", "Clear Cell Outputs", "", S::Cell, A::ClearCellOutputs)
        },
        command(
            "cell.clear_all",
            "Clear All Outputs",
            "",
            S::Cell,
            A::ClearAllOutputs,
        ),
        command("cell.move_up", "Move Cell Up", "K", S::Cell, A::MoveCellUp),
        command("cell.move_down", "Move Cell Down", "J", S::Cell, A::MoveCellDown),
        command(
            "cell.toggle_output",
            "Collapse/Expand Output",
            "O",
            S::Cell,
            A::ToggleCellOutput,
        ),
        Command {
            separator_before: true,
            ..command(
                "kernel.interrupt",
                "Interrupt Kernel",
                "Ctrl+.",
                S::Kernel,
                A::InterruptKernel,
            )
        },
        command(
            "kernel.restart",
            "Restart Kernel",
            "",
            S::Kernel,
            A::RestartKernel,
        ),
        command(
            "kernel.shutdown",
            "Shut Down Kernel",
            "",
            S::Kernel,
            A::ShutdownKernel,
        ),
        Command {
            separator_before: true,
            ..command(
                "kernel.install",
                "Install Python Kernel…",
                "",
                S::Kernel,
                A::InstallKernel,
            )
        },
        command(
            "kernel.install_packages",
            "Install Python Packages…",
            "",
            S::Kernel,
            A::InstallPackages,
        ),
        command(
            "kernel.refresh",
            "Refresh Kernel List",
            "",
            S::Kernel,
            A::RefreshKernels,
        ),
        command(
            "view.sidebar",
            "Toggle Sidebar",
            "Ctrl+B",
            S::View,
            A::ToggleSidebar,
        ),
        command("view.theme", "Cycle Theme", "Ctrl+T", S::View, A::CycleTheme),
        command(
            "view.preferences",
            "Preferences…",
            "Ctrl+,",
            S::View,
            A::Preferences,
        ),
        command(
            "view.refresh_files",
            "Refresh File Browser",
            "",
            S::View,
            A::RefreshFiles,
        ),
        Command {
            separator_before: true,
            ..command("help.about", "About CellCraft", "", S::Help, A::About)
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_ids_are_unique() {
        let registry = CommandRegistry::standard();
        let mut ids: Vec<&str> = registry.all().iter().map(|command| command.id).collect();
        ids.sort_unstable();
        let count = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), count);
    }

    #[test]
    fn every_section_has_commands() {
        let registry = CommandRegistry::standard();
        for section in Section::ALL {
            assert!(
                registry.in_section(section).next().is_some(),
                "{section:?} is empty"
            );
        }
    }
}
