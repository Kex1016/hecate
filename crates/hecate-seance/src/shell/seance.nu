# Seance's marks, in the shell it starts (settings › terminal › command marks).
$env.config.shell_integration.osc133 = true
$env.config.shell_integration.osc7 = true
# nushell marks where a command's output starts, but not what the command was
$env.config.hooks.pre_execution = (
    ($env.config.hooks?.pre_execution? | default [])
    | append {||
        # a mark of more than 2 KB is dropped whole: cut it, and not inside a byte's three signs
        let words = (
            commandline
            | str substring --grapheme-clusters 0..<600
            | url encode --all
            | str substring 0..<1800
            | str replace --regex '%.?$' ''
        )
        print -n $"\u{1b}]133;C;cmdline_url=($words)\u{1b}\\"
    }
)
