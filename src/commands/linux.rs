//! The commands of Linux: every signal of the kernel, and what else can be changed about a program that
//! runs. The names at the right are those of the command line.

use super::{command, Command, Group, Known, Send, Share};
use crate::icons::Icon;
use crate::sources::command::{signal_name, Reach};
use crate::sources::proc::{self, Priority};

pub const GROUPS: [Group; 8] = [Group::End, Group::Pause, Group::Ask, Group::Processor, Group::Drive, Group::Memory, Group::Sound, Group::Signal];

/// The groups side by side, so that the columns are about equally high.
pub fn columns(count: usize) -> Vec<Vec<Group>> {
    use Group::*;
    match count {
        3.. => vec![vec![End, Pause, Ask], vec![Processor, Drive, Memory, Sound], vec![Signal]],
        2 => vec![vec![End, Pause, Ask, Processor], vec![Signal, Drive, Memory, Sound]],
        _ => vec![GROUPS.to_vec()],
    }
}

/// Said while nothing is pointed at.
pub const HINT: &str = "Point at a command to read what it does. The names on the right are those of the command line. What does not fit this program is grey.";
pub const PROTECTED: &str = "part of the system";
pub const LOCKED: &str = "needs root";

/// Nothing is missing here.
pub const ONLY_THERE: [&str; 0] = [];

const fn signal(number: i32, title: &'static str, linux: &'static str, text: &'static str) -> Command {
    command(Send::Signal(number), Group::Signal, Icon::Bolt, title, linux, text)
}

pub const LIST: &[Command] = &[
    command(Send::Close, Group::End, Icon::Windows, "Ask it to end", "SIGTERM 15", "The usual way: it can save first and end in peace."),
    command(
        Send::Signal(2),
        Group::End,
        Icon::Bolt,
        "Interrupt it, Ctrl+C",
        "SIGINT 2",
        "As if you pressed Ctrl+C in its terminal. Many trainings save their state then.",
    ),
    command(Send::Signal(3), Group::End, Icon::Bolt, "Break it off, Ctrl+\\", "SIGQUIT 3", "Stronger than Ctrl+C: it ends and leaves a memory dump, if dumps are switched on."),
    command(
        Send::Signal(1),
        Group::End,
        Icon::Close,
        "Say that its terminal is closed",
        "SIGHUP 1",
        "Programs in a terminal end. Many services read their settings again instead.",
    ),
    command(Send::End, Group::End, Icon::Close, "End it now", "SIGKILL 9", "It stops at once. What it has not saved is lost."),
    command(Send::EndTree, Group::End, Icon::List, "End it and what it started", "kill -9 -group", "Also ends the other programs it has started. What they have not saved is lost."),
    command(
        Send::Restart,
        Group::End,
        Icon::Refresh,
        "Restart it",
        "",
        "Asks it to end and starts it again with the same words, in the same folder, with the same terminal or log file.",
    ),
    command(
        Send::Pause,
        Group::Pause,
        Icon::Pause,
        "Pause it",
        "SIGSTOP 19",
        "Freezes it: no more processor and graphics load, its memory stays taken. Its window does not react until it goes on.",
    ),
    command(Send::Signal(20), Group::Pause, Icon::Pause, "Pause it, Ctrl+Z", "SIGTSTP 20", "Like Ctrl+Z in its terminal. A program may tidy up first, or take no notice."),
    command(Send::Resume, Group::Pause, Icon::Play, "Let it go on", "SIGCONT 18", "It goes on where it stopped."),
    command(Send::PauseFor(60), Group::Pause, Icon::Clock, "Pause it for 1 minute", "", "It goes on by itself, also when you close Pulse before that."),
    command(Send::PauseFor(600), Group::Pause, Icon::Clock, "Pause it for 10 minutes", "", "It goes on by itself, also when you close Pulse before that."),
    command(Send::PauseFor(3600), Group::Pause, Icon::Clock, "Pause it for 1 hour", "", "It goes on by itself, also when you close Pulse before that."),
    command(Send::Answer, Group::Ask, Icon::Bell, "What is it doing?", "kill -0", "Tells whether it works, waits, is paused or hangs at a drive."),
    command(Send::CommandLine, Group::Ask, Icon::Doc, "Copy its command line", "ps -o args", "The words it was started with, to paste them somewhere."),
    command(Send::File, Group::Ask, Icon::Folder, "Show its file", "which", "Opens the folder in which its program file lies."),
    command(Send::LookUp, Group::Ask, Icon::Search, "Look it up online", "", "Searches the web for the name of the file."),
    command(Send::Priority(Priority::High), Group::Processor, Icon::Gauge, "High priority", "nice -10", "It goes before nearly everything. Only root may do that."),
    command(Send::Priority(Priority::Above), Group::Processor, Icon::Gauge, "Raised priority", "nice -5", "It goes before normal programs. Only root may do that."),
    command(Send::Priority(Priority::Normal), Group::Processor, Icon::Gauge, "Normal priority", "nice 0", "What Linux gives every program."),
    command(
        Send::Priority(Priority::Below),
        Group::Processor,
        Icon::Gauge,
        "Low priority",
        "nice 10",
        "It steps back behind normal programs. Good for long jobs while you work. Only root can take that back.",
    ),
    command(
        Send::Priority(Priority::Idle),
        Group::Processor,
        Icon::Gauge,
        "Lowest priority",
        "nice 19",
        "It gets next to nothing while others want the processor. Only root can take that back.",
    ),
    command(Send::Efficiency(true), Group::Processor, Icon::Moon, "Only when nobody else works", "chrt -i 0", "It gets only the time that nobody else wants. Only root can take that back."),
    command(Send::Efficiency(false), Group::Processor, Icon::Bolt, "Back among the others", "chrt -o 0", "It gets its share of the processor again."),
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
        Send::Memory(1),
        Group::Memory,
        Icon::Ram,
        "First to go without memory",
        "oom +800",
        "When the memory is used up, Linux ends a program to save the rest. This one is taken first.",
    ),
    command(Send::Memory(5), Group::Memory, Icon::Ram, "Judged like the others", "oom 0", "When the memory is used up, it is treated like every program."),
    command(Send::Mute(true), Group::Sound, Icon::Block, "Mute it", "pactl", "Like the volume mixer of the desktop."),
    command(Send::Mute(false), Group::Sound, Icon::Bell, "Sound on again", "pactl", "It can be heard again."),
    signal(10, "Own signal 1", "SIGUSR1 10", "What it does is up to the program: some tell how far they are. One that does not know it ends."),
    signal(12, "Own signal 2", "SIGUSR2 12", "What it does is up to the program. One that does not know it ends."),
    signal(28, "Draw its text screen anew", "SIGWINCH 28", "Says that the size of its terminal changed. Helps when a program in a terminal looks broken."),
    signal(6, "Abort", "SIGABRT 6", "It ends as after an error inside it and leaves a memory dump, if dumps are switched on."),
    signal(14, "Alarm clock", "SIGALRM 14", "The time it set itself is over. One that set none ends."),
    signal(17, "A helper has ended", "SIGCHLD 17", "It looks after the programs it started. Harmless: most take no notice."),
    signal(23, "Urgent data", "SIGURG 23", "Something urgent came in over the network. Harmless: most take no notice."),
    signal(29, "Data is ready", "SIGIO 29", "Something can be read. One that does not expect it ends."),
    signal(13, "Nobody reads it any more", "SIGPIPE 13", "What it writes goes nowhere. Most programs end."),
    signal(21, "Reading out of turn", "SIGTTIN 21", "As if it wanted to read from a terminal while another program has it: it pauses."),
    signal(22, "Writing out of turn", "SIGTTOU 22", "As if it wanted to write to a terminal while another program has it: it pauses."),
    signal(24, "Processor time is used up", "SIGXCPU 24", "It has used the processor time it was given. It ends."),
    signal(25, "File too large", "SIGXFSZ 25", "It has written a larger file than it may. It ends."),
    signal(26, "Clock of its own time", "SIGVTALRM 26", "The processor time it set itself is over. One that set none ends."),
    signal(27, "Clock for measuring", "SIGPROF 27", "For tools that measure programs. One that does not expect it ends."),
    signal(30, "The power fails", "SIGPWR 30", "Tells services that the power goes. Others end."),
    signal(11, "Memory fault", "SIGSEGV 11", "It ends as after a crash, with a memory dump if dumps are switched on."),
    signal(7, "Bus error", "SIGBUS 7", "It ends as after a wrong access to memory."),
    signal(8, "Arithmetic error", "SIGFPE 8", "It ends as after a division by zero."),
    signal(4, "Illegal instruction", "SIGILL 4", "It ends as if the processor did not know one of its instructions."),
    signal(5, "Trap for debuggers", "SIGTRAP 5", "Stops it for a debugger. Without one it ends."),
    signal(16, "Stack fault", "SIGSTKFLT 16", "No kernel sends it today. One that does not expect it ends."),
    signal(31, "Unknown system call", "SIGSYS 31", "It ends as after asking the kernel for something it does not know."),
];

/// Signals that a program takes no notice of, or that only pause it.
const MILD: [i32; 6] = [17, 20, 21, 22, 23, 28];

/// It ends something for good and asks for a second click.
pub fn is_grave(what: Send) -> bool {
    matches!(what, Send::Signal(number) if !MILD.contains(&number))
}

/// Nothing here works on windows alone.
pub fn is_harmless(_what: Send) -> bool {
    false
}

/// In a word or two why it cannot be sent now.
pub fn blocked(what: Send, known: &Known, _reach: &Reach) -> Option<&'static str> {
    let details = known.details;
    let needs_root = match what {
        Send::Priority(wanted) => details.priority.is_some_and(|now| wanted.is_above(now)) && !proc::may_have(wanted),
        Send::Efficiency(false) => details.efficiency == Some(true) && !proc::may_have(details.priority.unwrap_or(Priority::Normal)),
        _ => false,
    };
    needs_root.then_some(LOCKED)
}

/// It is like that already.
pub fn holds(_what: Send, _reach: &Reach) -> bool {
    false
}

/// The words when it worked.
pub fn done(what: Send, name: &str) -> String {
    match what {
        Send::Signal(number) => format!("{name} was sent SIG{}.", signal_name(number)),
        Send::Memory(1) => format!("When the memory is used up, {name} is ended first."),
        Send::Memory(_) => format!("When the memory is used up, {name} is treated like every program."),
        _ => format!("Sent to {name}."),
    }
}

#[cfg(test)]
mod tests {
    use super::super::matching;
    use super::*;
    use crate::sources::command::SIGNALS;

    fn found(search: &str) -> Vec<&'static str> {
        matching(search).iter().map(|c| c.title).collect()
    }

    #[test]
    fn every_signal_can_be_sent() {
        for (i, name) in SIGNALS.iter().enumerate() {
            let words = format!("SIG{name} {}", i + 1);
            assert_eq!(LIST.iter().filter(|entry| entry.linux == words).count(), 1, "{words}");
        }
        for entry in LIST {
            if let Send::Signal(number) = entry.what {
                assert_eq!(entry.linux, format!("SIG{} {number}", signal_name(number)));
            }
        }
    }

    #[test]
    fn signals_are_found_by_name_and_number() {
        assert_eq!(found("9"), ["End it now"]);
        assert_eq!(found("15"), ["Ask it to end"]);
        assert_eq!(found("usr1"), ["Own signal 1"]);
        assert_eq!(found("STOP")[0], "Pause it");
        assert_eq!(found("cont")[0], "Let it go on");
        assert_eq!(found("mute")[0], "Mute it");
        assert_eq!(found("").len(), LIST.len());
    }
}
