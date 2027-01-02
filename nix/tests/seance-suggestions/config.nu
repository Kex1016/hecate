# The user's own nushell config in the test: CakeOS' completion settings and carapace, a bare prompt,
# and two files that say what the shell did. Used by ../vm-seance-suggestions.nix.
$env.config.show_banner = false
# It would draw under the line, where the test looks for lists.
$env.config.status_line.enable = false
$env.config.completions.algorithm = "fuzzy"
$env.config.completions.case_sensitive = false
$env.config.history = {file_format: "plaintext", sync_on_enter: true, max_size: 1000, isolation: false}
$env.PROMPT_COMMAND = {|| "" }
$env.PROMPT_COMMAND_RIGHT = {|| "" }
$env.PROMPT_INDICATOR = "> "
source carapace.nu
# A line for each prompt, with the shell's process, and one for each line that ran.
$env.config.hooks.pre_prompt = (
    $env.config.hooks.pre_prompt? | default []
    | append {|| $"($nu.pid)\n" | save --append $"/tmp/suggest-($env.USER)/prompts" }
)
$env.config.hooks.pre_execution = (
    $env.config.hooks.pre_execution? | default []
    | append {|| $"(commandline)\n" | save --append $"/tmp/suggest-($env.USER)/ran" }
)
# A pair for each step, so that one step's history puts nothing into another's list. The blank line keeps
# these words from being the first command's description.

def zzmarkalpha [] {}
def zzmarkbravo [] {}
def vvkeyalpha [] {}
def vvkeybravo [] {}
def wwtabalpha [] {}
def wwtabbravo [] {}
def ppclickalpha [] {}
def ppclickbravo [] {}
