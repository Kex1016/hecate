# Seance's suggestions, in the nushell it starts. Nothing of it stays visible in the session: no variable, no
# command, and no job while the prompt is quiet.
#
# At every change nushell asks its hinter for the grey rest of the line. That is where Seance is told the line.
# Its answer says whether a lookup is wanted, and that runs beside the typing, in a job.
do --env {
    const SOCKET = (path self | path dirname | path join "socket")
    const JOB = "Seance suggestions"
    # of the messages to itself that Seance didn't answer in time, and that it does again
    const LATE = 7326
    const BACK = 7327
    # and that it knows nothing of this shell yet
    const NEW = 7328
    # so long a key waits for Seance
    const WAIT = 50ms
    # Seance refuses more than 64 KiB, and 1 MiB with the history
    const MOST = 60_000
    const MOST_HISTORY = 1_000_000
    # of a line, in bytes: written as JSON it can grow sixfold
    const MOST_LINE = 8_000
    source (if (version).major > 0 or (version).minor >= 117 { "since-117.nu" } else { "before-117.nu" })

    # Everything stays as it is where there could be no list: without colours nushell never asks its hinter, and a
    # nushell built without its own `http` would start a program of that name.
    let needed = (which "http post" "commandline complete" "job spawn" "job recv" "scope commands")
    if not (config use-colors) or ($needed | where type == built-in | length) != 5 { return }

    def send [path: string, wait: duration]: string -> any {
        # With a socket given, nushell goes past a proxy. What is typed must not depend on that.
        hide-env --ignore-errors http_proxy HTTP_PROXY https_proxy HTTPS_PROXY ALL_PROXY
        # as plain text, or nushell would read the JSON and write it again, with more room between everything
        http post --content-type text/plain --max-time $wait --unix-socket $SOCKET $"http://127.0.0.1/($path)" $in
    }

    # A message to this thread is the only thing that one call of the hinter can leave for the next.
    def is-there [tag: int]: nothing -> bool {
        try { job recv --tag $tag --timeout 0sec; true } catch { false }
    }

    def is-late []: nothing -> bool {
        let late = (is-there $LATE)
        let back = (is-there $BACK)
        $late and not $back
    }

    def stop-lookups [] {
        for job in (job list | where description? == $JOB) { try { job kill $job.id } }
    }

    # As many of them as fit, the first ones first.
    def fit [room: int]: list<string> -> list<string> {
        mut room = $room
        mut some = []
        for text in $in {
            $room -= ($text | str length) + 1
            if $room < 0 { break }
            $some ++= [$text]
        }
        $some
    }

    def signature [name: string, commands: table]: nothing -> any {
        let command = ($commands | where name == $name)
        if ($command | is-empty) { return null }
        let command = ($command | first)
        let signatures = ($command.signatures | values)
        {
            name: $command.name
            about: $command.description
            parameters: ($signatures | get 0? | default [] | where parameter_type not-in [input output])
            types: ($signatures | each {|one|
                [input output] | each {|end| $one | where parameter_type == $end | get 0?.syntax_shape }
            })
        }
    }

    def lookup [told: record, number: int, asked: bool] {
        let before = ($told.line | str substring --utf-8-bytes 0..<$told.pos)
        let place = (place $before)
        if not $asked {
            # Nothing may be started only because somebody types. nushell's own knowledge needs no program, but the
            # user's completers do. The one for programs is left out, and the others find none, so there is no `git`
            # to ask. An empty PATH would be worse than a full one: it means the folder that the shell is in. Only the
            # names of programs need PATH, and where those stand no completer is asked.
            $env.config.completions.external.completer = {|| null }
            if not (is-name $before $place) { $env.PATH = [/dev/null] }
        }
        # carapace's words for "it went wrong"
        let found = ($before | commandline complete --detailed | where value not-in [ERR _])
        let rows = ($found | first 200)
        let more = ($found | length) > 200

        let post = {|rows: list<string>, signature: string|
            let rest = $'"place":($place | to json --raw),"signature":($signature)'
            let fits = ($rows | fit ($MOST - 100 - ($rest | str length)))
            let more = $more or ($fits | length) < ($rows | length)
            $'{"number":($number),"more":($more),($rest),"rows":[($fits | str join ",")]}' | send list 1sec | ignore
        }
        let plain = ($rows | each { to json --raw })
        do $post $plain "null"

        # What the commands take needs 10 ms more, so that comes second.
        let name = if $place == null or $place.kind == command { null } else { $place.command.0? }
        let names = ($rows | where kind? == command and type? != external | each { get value })
        if $name == null and ($names | is-empty) { return }
        let commands = (scope commands | where name == $name or name in $names)
        if ($commands | is-empty) { return }
        mut room = $MOST - ($plain | str join | str length) - 10_000
        mut full = []
        for row in ($rows | zip $plain) {
            # a large one is left out and smaller ones still have room
            let signature = if $row.0.value in $names and $room > 500 { signature $row.0.value $commands }
            let text = if $signature == null { $row.1 } else { $row.0 | insert signature $signature | to json --raw }
            let left = $room - ($text | str length) + ($row.1 | str length)
            $full ++= [(if $left < 0 { $row.1 } else { $room = $left; $text })]
        }
        do $post $full (if $name == null { null } else { signature $name $commands } | to json --raw)
    }

    # not one of the lookups: the next key doesn't stop it
    def say-hello [] {
        beside "Seance history" {
            try {
                let ran = if $nu.history-enabled { history | last 5000 | reverse } else { [] }
                # A history in plain text has nothing but the lines. Of older ones they are enough, as that leaves room
                # for more.
                let full = if ($ran.0?.start_timestamp? == null) { 0 } else { 2000 }
                let lines = ($ran | enumerate | each {|one|
                    let ran = $one.item
                    if $one.index >= $full { $ran.command } else {
                        {
                            line: $ran.command
                            when: ($ran.start_timestamp? | if $in != null { into int })
                            cwd: $ran.cwd?
                            took: ($ran.duration? | if $in != null { into int })
                            status: $ran.exit_status?
                        }
                    } | to json --raw
                })
                let lines = ($lines | fit $MOST_HISTORY | reverse | str join ",")
                $'{"nushell":"((version).version)","history":[($lines)]}' | send hello 5sec | ignore
            }
        }
    }

    let user = {
        # switched off: the line is told all the same, but nothing grey is shown
        hints: $env.config.show_hints
        hinter: $env.config.hinter.closure?
    }
    $env.config.show_hints = true
    $env.config.hinter.closure = {|told|
        let rest = try {
            stop-lookups
            if (is-there $NEW) { say-hello }
            # Seance goes by this, as one that is late can come after a newer one
            let now = (date now | into int)
            # too long to be told. Seance has to hear that what it knew is over
            let told = if ($told.line | str length) > $MOST_LINE { {line: "", pos: 0, cwd: $told.cwd} } else { $told }
            let line = ($told | to json --raw)
            let late = (is-late)
            let reply = if not $late { try { $line | send $"line?($now)" $WAIT } }
            if $reply == null {
                # Seance is busy, or was stopped. It gets the line once it has time, and no key waits for it
                # again before it is as fast as it should be.
                1 | job send 0 --tag $LATE
                beside $JOB {
                    try {
                        let begin = (date now)
                        let reply = ($line | send $"line?($now)" 1sec)
                        if (date now) - $begin < $WAIT { 1 | job send 0 --tag $BACK }
                        if $reply.look != no { lookup $told $reply.number ($reply.look == asked) }
                    }
                }
            } else if $reply.look != no {
                beside $JOB {
                    try { lookup $told $reply.number ($reply.look == asked) }
                }
            }
            $reply.rest?
        } catch { null }
        let own = if $user.hinter != null { try { do $user.hinter $told } }
        if $own != null { $own } else if $user.hints { $rest }
    }

    # Before the user's own: nushell runs no more of them after one that fails, and the next waits for a slow one.
    $env.config.hooks.pre_execution = (
        $env.config.hooks.pre_execution? | default [] | prepend {||
            try {
                stop-lookups
                let path = $"ran?(date now | into int)"
                let late = (is-late)
                let line = (commandline)
                let kept = $nu.history-enabled and not ($env.config.history.ignore_space_prefixed and ($line | str starts-with " "))
                let line = if $kept and ($line | str length) <= $MOST_LINE { $line }
                let line = ({line: $line} | to json --raw)
                if $late and $QUIET_END { beside $JOB { try { $line | send $path 1sec } } } else { $line | send $path $WAIT }
            } | ignore
        }
    )
    # Ctrl c gives a new prompt and runs nothing. None may be drawn while a job runs (see the end), and what one
    # has begun to send still arrives when it is stopped.
    $env.config.hooks.pre_prompt = (
        $env.config.hooks.pre_prompt? | default [] | prepend {|| stop-lookups; is-late | ignore }
    )

    # Seance's list takes the place of nushell's. F20 makes nushell tell its line once more.
    let keys = (
        $env.config.keybindings
        | where {|key| ($key.event? | to nuon) !~ '\b(ide_)?completion_menu\b' }
        | append {name: seance_suggestions, modifier: none, keycode: f20, mode: [emacs vi_insert helix_insert], event: {send: repaint}}
    )
    # before 0.117 what is given is added to what is there, unless that is nothing
    $env.config.keybindings = []
    $env.config.keybindings = $keys
    # The list has it above the rows. nushell's messages about mistakes stay
    if $env.config.status_line?.signature? != null { $env.config.status_line.signature = false }

    # Not now: a prompt that is drawn while a job runs looks for news of it ten times a second until the next one.
    1 | job send 0 --tag $NEW
}
