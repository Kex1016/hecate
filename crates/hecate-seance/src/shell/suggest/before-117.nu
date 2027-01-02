# The same as in since-117.nu, for a nushell that is older.

# It says so when a job still runs, and wants a second `exit`.
const QUIET_END = false

# So there is none of these for long.
def beside [name: string, what: closure] {
    job spawn --description $name $what
}

# It can't say where in a command the cursor is.
def place [before: string]: nothing -> any { null }

# Whether the name of a program may stand there, and no completer is asked. Sure only where a line or a part of a
# pipe begins, with no quotes that could make that look so.
def is-name [before: string, place: any]: nothing -> bool {
    $before =~ '^([^''"`(){}\[\]]*[|;])?\s*[^\s''"`|;(){}\[\]]*$'
}
