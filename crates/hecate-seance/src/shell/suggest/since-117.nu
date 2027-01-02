# What nushell can do since 0.117.

# Whether nushell ends without a word when one of these jobs still runs.
const QUIET_END = true

# A job that doesn't keep the shell from ending.
def beside [name: string, what: closure] {
    job spawn --auto-kill --description $name $what
}

# Where in a command the end of `before` is.
def place [before: string]: nothing -> any {
    $before | commandline complete --input | get place
}

# Whether the name of a program may stand there, and no completer is asked.
def is-name [before: string, place: any]: nothing -> bool {
    let word = ($before | str substring --utf-8-bytes $place.target.start..)
    $place.kind in [command external-arg] and $word !~ '\s'
}
