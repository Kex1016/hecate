# haiiro's prompt line, `@ ~/path » `: `@` love, path foam, `»` rose (love after a failure).
{
    add_newline = false;
    format = builtins.concatStringsSep "" [
        "[@](fg:#eb6f92) "
        "$hostname"
        "\${custom.remote_host}"
        "$directory"
        "$git_branch"
        "$git_status"
        "$nix_shell"
        "$cmd_duration"
        "$character"
    ];

    directory = {
        format = "[$path]($style)[$read_only]($read_only_style) ";
        style = "fg:#9ccfd8";
        read_only = " ro";
        read_only_style = "fg:#eb6f92";
        truncation_length = 3;
        truncate_to_repo = false;
        home_symbol = "~";
    };

    git_branch = {
        symbol = "";
        format = "[$branch]($style) ";
        style = "fg:#c4a7e7";
    };
    git_status = {
        format = "[($all_status$ahead_behind )]($style)";
        style = "fg:#f6c177";
        conflicted = "!";
        modified = "*";
        staged = "+";
        untracked = "?";
        deleted = "x";
        renamed = ">";
        stashed = "$";
        ahead = "^$count";
        behind = "v$count";
        diverged = "^$ahead_count v$behind_count";
    };

    nix_shell = {
        format = "[nix]($style) ";
        style = "fg:#6e6a86";
        heuristic = false;
    };
    cmd_duration = {
        min_time = 2000;
        format = "[$duration]($style) ";
        style = "fg:#6e6a86";
    };

    character = {
        success_symbol = "[» ](fg:#ebbcba)";
        error_symbol = "[» ](fg:#eb6f92)";
        vimcmd_symbol = "[« ](fg:#ebbcba)";
    };

    # Over SSH only, in muted. ssh_only reads SSH_CONNECTION / SSH_CLIENT / SSH_TTY.
    hostname = {
        ssh_only = true;
        ssh_symbol = "";
        format = "[$hostname]($style) ";
        style = "fg:#6e6a86";
    };

    # Fallback if Tailscale SSH sets none of those (a §12 check): remote mode's
    # flag file (§5), shown only when ssh_only above stayed quiet. `when` is sh: starship
    # runs it with $STARSHIP_SHELL otherwise, which is nu here.
    custom.remote_host = {
        shell = [ "sh" ];
        when = ''test -e "$XDG_RUNTIME_DIR/cakeos-remote" && test -z "$SSH_CONNECTION$SSH_CLIENT$SSH_TTY"'';
        command = "uname -n";
        format = "[$output]($style) ";
        style = "fg:#6e6a86";
    };
}
