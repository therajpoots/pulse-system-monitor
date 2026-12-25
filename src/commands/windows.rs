//! The commands of Windows. Where Linux has a name for the same thing, it stands at the right.

use super::{command, Command, Group, Known, Send, Share};
use crate::icons::Icon;
use crate::sources::command::{OnWindow, Reach, Signal};
use crate::sources::proc::Priority;

pub const GROUPS: [Group; 8] = [Group::End, Group::Pause, Group::Ask, Group::Processor, Group::Drive, Group::Memory, Group::Window, Group::Sound];

/// The groups side by side, so that the columns are about equally high.
pub fn columns(count: usize) -> Vec<Vec<Group>> {
    use Group::*;
    match count {
        3.. => vec![vec![End, Pause, Ask], vec![Processor, Drive, Memory], vec![Window, Sound]],
        2 => vec![vec![End, Pause, Processor], vec![Window, Sound, Drive, Memory, Ask]],
        _ => vec![GROUPS.to_vec()],
    }
}

/// Said while nothing is pointed at.
pub const HINT: &str = "Point at a command to read what it does. The names on the right are those of Linux. What does not fit this program is grey.";
pub const PROTECTED: &str = "part of Windows";
pub const LOCKED: &str = "needs administrator";

pub const LIST: &[Command] = &[
    command(Send::Close, Group::End, Icon::Windows, "Ask it to close", "SIGTERM 15", "Like the X of its window: it can save first and may ask you."),
    command(
        Send::Terminal(Signal::Interrupt),
        Group::End,
        Icon::Bolt,
        "Interrupt it, Ctrl+C",
        "SIGINT 2",
        "As if you pressed Ctrl+C in its terminal. Many trainings save their state then. Every program in that terminal gets it.",
    ),
    command(
        Send::Terminal(Signal::Break),
        Group::End,
        Icon::Bolt,
        "Break it off, Ctrl+Break",
        "SIGQUIT 3",
        "Stronger than Ctrl+C: nearly every program in that terminal ends at once.",
    ),
    command(
        Send::Terminal(Signal::Hangup),
        Group::End,
        Icon::Close,
        "Close its terminal",
        "SIGHUP 1",
        "Closes the window of its terminal. The programs in it get a few seconds to finish.",
    ),
    command(Send::End, Group::End, Icon::Close, "End it now", "SIGKILL 9", "It stops at once. What it has not saved is lost."),
    command(Send::EndTree, Group::End, Icon::List, "End it and what it started", "kill -9 -group", "Also ends the other programs it has started. What they have not saved is lost."),
    command(
        Send::Restart,
        Group::End,
        Icon::Refresh,
        "Restart it",
        "",
        "Ends it and starts it again with the same words in the same folder. One with a window is asked to close first, one without is ended at once.",
    ),
    command(
        Send::RestartAsAdministrator,
        Group::End,
        Icon::Shield,
        "Restart it as administrator",
        "sudo",
        "Like \"Restart it\", but with administrator rights. Windows asks you first.",
    ),
    command(
        Send::Pause,
        Group::Pause,
        Icon::Pause,
        "Pause it",
        "SIGSTOP 19",
        "Freezes it: no more processor and graphics load, its memory stays taken. Its window does not react until it goes on.",
    ),
    command(Send::Resume, Group::Pause, Icon::Play, "Let it go on", "SIGCONT 18", "It goes on where it stopped."),
    command(Send::PauseFor(60), Group::Pause, Icon::Clock, "Pause it for 1 minute", "", "It goes on by itself, also when you close Pulse before that."),
    command(Send::PauseFor(600), Group::Pause, Icon::Clock, "Pause it for 10 minutes", "", "It goes on by itself, also when you close Pulse before that."),
    command(Send::PauseFor(3600), Group::Pause, Icon::Clock, "Pause it for 1 hour", "", "It goes on by itself, also when you close Pulse before that."),
    command(Send::Answer, Group::Ask, Icon::Bell, "Does it answer?", "kill -0", "Asks its window for a sign of life and tells how long that took."),
    command(Send::CommandLine, Group::Ask, Icon::Doc, "Copy its command line", "ps -o args", "The words it was started with, to paste them somewhere."),
    command(Send::File, Group::Ask, Icon::Folder, "Show its file", "which", "Opens the folder in which its program file lies."),
    command(Send::LookUp, Group::Ask, Icon::Search, "Look it up online", "", "Searches the web for the name of the file."),
    command(
        Send::Priority(Priority::High),
        Group::Processor,
        Icon::Gauge,
        "High priority",
        "nice -10",
        "It goes before nearly everything. The PC can feel slow while it is busy.",
    ),
    command(Send::Priority(Priority::Above), Group::Processor, Icon::Gauge, "Raised priority", "nice -5", "It goes before normal programs."),
    command(Send::Priority(Priority::Normal), Group::Processor, Icon::Gauge, "Normal priority", "nice 0", "What Windows gives every program."),
    command(
        Send::Priority(Priority::Below),
        Group::Processor,
        Icon::Gauge,
        "Low priority",
        "nice 10",
        "It steps back behind normal programs. Good for long jobs while you work.",
    ),
    command(Send::Priority(Priority::Idle), Group::Processor, Icon::Gauge, "Lowest priority", "nice 19", "It works only when nothing else wants the processor."),
    command(Send::Efficiency(true), Group::Processor, Icon::Moon, "Efficiency mode", "", "Low clocks: cooler and quieter, but slower."),
    command(Send::Efficiency(false), Group::Processor, Icon::Bolt, "Full speed", "", "Takes the efficiency mode away."),
    command(Send::Processors(Share::One), Group::Processor, Icon::Chip, "Only one processor", "taskset 1", "All its work shares one processor. The others stay free."),
    command(Send::Processors(Share::Half), Group::Processor, Icon::Chip, "Half of the processors", "taskset", "The other half stays free for the rest of the PC."),
    command(Send::Processors(Share::All), Group::Processor, Icon::Chip, "All processors", "taskset", "It may use every processor, as usual."),
    command(Send::Drive(2), Group::Drive, Icon::Disk, "Normal turn at the drive", "ionice -c 2", "It reads and writes like every other program."),
    command(Send::Drive(1), Group::Drive, Icon::Disk, "Others go first at the drive", "ionice -n 7", "Its reading and writing waits while other programs need the drive."),
    command(
        Send::Drive(0),
        Group::Drive,
        Icon::Disk,
        "Last at the drive",
        "ionice -c 3",
        "It reads and writes like a background task: only when nobody else needs the drive.",
    ),
    command(
        Send::GiveBack,
        Group::Memory,
        Icon::Ram,
        "Give back unused memory",
        "",
        "Takes what it does not use at the moment out of the RAM. What it needs again comes back by itself.",
    ),
    command(
        Send::Memory(1),
        Group::Memory,
        Icon::Ram,
        "Its memory goes first",
        "",
        "When the RAM gets short, Windows moves the memory of this program into the page file first.",
    ),
    command(Send::Memory(5), Group::Memory, Icon::Ram, "Its memory stays as usual", "", "Windows treats its memory like that of every program."),
    command(Send::Window(OnWindow::Front), Group::Window, Icon::Windows, "Bring it to the front", "", "Its window comes up, also when it was minimised."),
    command(Send::Window(OnWindow::Minimise), Group::Window, Icon::Windows, "Minimise it", "", "Only its button in the task bar stays."),
    command(Send::Window(OnWindow::Maximise), Group::Window, Icon::Expand, "Maximise it", "", "Its window fills the screen."),
    command(Send::Window(OnWindow::Restore), Group::Window, Icon::Windows, "Back to its normal size", "", "Neither minimised nor maximised."),
    command(
        Send::Window(OnWindow::Middle),
        Group::Window,
        Icon::Windows,
        "Into the middle of the screen",
        "",
        "Helps when a window lies outside the screen. One that is too large gets smaller.",
    ),
    command(Send::Window(OnWindow::NextScreen), Group::Window, Icon::Windows, "To the next screen", "", "Moves its window to the screen to the right, from the last one to the first."),
    command(Send::Window(OnWindow::Top(true)), Group::Window, Icon::Tray, "Always on top", "", "Its window stays above the others."),
    command(Send::Window(OnWindow::Top(false)), Group::Window, Icon::Tray, "Not on top any more", "", "Other windows may cover it again."),
    command(Send::Window(OnWindow::SeeThrough(true)), Group::Window, Icon::Dot, "Make it see-through", "", "You can read what lies behind its window."),
    command(Send::Window(OnWindow::SeeThrough(false)), Group::Window, Icon::Dot, "Make it solid again", "", "Takes the see-through look away."),
    command(
        Send::Window(OnWindow::Hide),
        Group::Window,
        Icon::Moon,
        "Hide its window",
        "",
        "It goes on without a window and without a button in the task bar. The window comes back with the next command, or when you close Pulse.",
    ),
    command(Send::Window(OnWindow::Show), Group::Window, Icon::Windows, "Show the hidden window", "", "Brings back what was hidden here."),
    command(Send::Window(OnWindow::Redraw), Group::Window, Icon::Refresh, "Draw it anew", "SIGWINCH 28", "Helps when parts of its window stay blank."),
    command(Send::Window(OnWindow::Blink), Group::Window, Icon::Bell, "Blink", "", "Its window and its button in the task bar blink, so you can find it."),
    command(Send::Mute(true), Group::Sound, Icon::Block, "Mute it", "", "Like the volume mixer of Windows. Windows remembers it for this program."),
    command(Send::Mute(false), Group::Sound, Icon::Bell, "Sound on again", "", "It can be heard again."),
];

/// Signals of Linux that Windows has no counterpart for.
pub const ONLY_THERE: [&str; 21] = [
    "ILL", "TRAP", "ABRT", "BUS", "FPE", "USR1", "SEGV", "USR2", "PIPE", "ALRM", "STKFLT", "CHLD", "TSTP", "TTIN", "TTOU", "URG", "XCPU", "XFSZ", "VTALRM", "PROF", "SYS",
];

/// It ends something for good and asks for a second click.
pub fn is_grave(what: Send) -> bool {
    matches!(what, Send::Terminal(_) | Send::RestartAsAdministrator)
}

/// It works on the windows, which does the program itself no harm.
pub fn is_harmless(what: Send) -> bool {
    matches!(what, Send::Window(_) | Send::Close)
}

/// In a word or two why it cannot be sent now.
pub fn blocked(what: Send, _known: &Known, reach: &Reach) -> Option<&'static str> {
    let no = |blocked: bool, why: &'static str| blocked.then_some(why);
    match what {
        Send::Window(OnWindow::Show) => no(reach.hidden == 0, "nothing hidden"),
        Send::Close | Send::Window(_) if reach.windows == 0 => Some("no window"),
        Send::Window(OnWindow::NextScreen) => no(reach.screens < 2, "one screen"),
        Send::Terminal(_) => no(!reach.terminal, "no terminal"),
        _ => None,
    }
}

/// It is like that already.
pub fn holds(what: Send, reach: &Reach) -> bool {
    match what {
        Send::Window(OnWindow::Top(true)) => reach.on_top,
        Send::Window(OnWindow::SeeThrough(true)) => reach.see_through,
        _ => false,
    }
}

/// The words when it worked.
pub fn done(what: Send, name: &str) -> String {
    match what {
        Send::Terminal(Signal::Interrupt) => format!("{name} was sent Ctrl+C."),
        Send::Terminal(Signal::Break) => format!("{name} was sent Ctrl+Break."),
        Send::Terminal(Signal::Hangup) => format!("The terminal of {name} was closed."),
        Send::RestartAsAdministrator => format!("{name} was started again as administrator."),
        Send::Memory(1) => format!("When the RAM gets short, the memory of {name} goes first."),
        Send::Memory(_) => format!("The memory of {name} is treated as usual again."),
        Send::Window(OnWindow::Front) => format!("{name} is in front."),
        Send::Window(OnWindow::Minimise) => format!("{name} is minimised."),
        Send::Window(OnWindow::Maximise) => format!("{name} is maximised."),
        Send::Window(OnWindow::Restore) => format!("{name} has its normal size again."),
        Send::Window(OnWindow::Top(true)) => format!("{name} stays above the other windows."),
        Send::Window(OnWindow::Top(false)) => format!("Other windows may cover {name} again."),
        Send::Window(OnWindow::Hide) => format!("{name} goes on without a window. \"Show the hidden window\" brings it back."),
        Send::Window(OnWindow::Show) => format!("The window of {name} is back."),
        Send::Window(OnWindow::SeeThrough(true)) => format!("You can look through {name} now."),
        Send::Window(OnWindow::SeeThrough(false)) => format!("{name} is solid again."),
        Send::Window(OnWindow::Middle) => format!("{name} is in the middle of its screen."),
        Send::Window(OnWindow::NextScreen) => format!("{name} is on the next screen."),
        Send::Window(OnWindow::Redraw) => format!("{name} was told to draw its window anew."),
        Send::Window(OnWindow::Blink) => format!("{name} blinks in the task bar."),
        _ => format!("Sent to {name}."),
    }
}

#[cfg(test)]
mod tests {
    use super::super::matching;
    use super::*;

    fn found(search: &str) -> Vec<&'static str> {
        matching(search).iter().map(|c| c.title).collect()
    }

    #[test]
    fn signals_are_found_by_name_and_number() {
        assert_eq!(found("9"), ["End it now"]);
        assert_eq!(found("15"), ["Ask it to close"]);
        assert_eq!(found("sigterm"), ["Ask it to close"]);
        assert_eq!(found("STOP")[0], "Pause it");
        assert_eq!(found("cont")[0], "Let it go on");
        assert_eq!(found("hup"), ["Close its terminal"]);
        assert_eq!(found("mute")[0], "Mute it");
        assert_eq!(found("priority").len(), 5);
        assert!(found("usr1").is_empty() && ONLY_THERE.contains(&"USR1"));
        assert_eq!(found("").len(), LIST.len());
    }
}
