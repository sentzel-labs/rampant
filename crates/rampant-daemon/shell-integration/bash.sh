# Marks prompts and commands with OSC 133 in the bash of a Rampant terminal.
#
# rampantd starts bash 4 and later as `bash --posix -l` with ENV naming this
# file, which bash then reads instead of the user's startup files. The bash 3
# of macOS doesn't read ENV and is started with this file as its --rcfile.
# Either way this file reads what a login shell reads, in the same order.
# Everything it defines starts with `_rampant_`, and nothing is exported.

# The functions come first: an alias of the user's can't change them.

_rampant_return() { builtin return "$1"; }

# The first command of PROMPT_COMMAND, where the last can't see the exit status
# of the user's command.
_rampant_keep() {
  _rampant_code=$?
  builtin return "$_rampant_code"
}

# Whether the user's setup sends the marks: in its prompts, its traps or a
# hook. $1 is its DEBUG trap.
_rampant_sent_already() {
  if [[ -n "${ITERM_SHELL_INTEGRATION_INSTALLED-}" ]]; then builtin return 0; fi
  builtin local hooks
  hooks=$(
    builtin set -f
    IFS=$' \t\n;&|\''
    # With no name it would print every function.
    builtin declare -f _rampant_return ${PROMPT_COMMAND[*]-} ${precmd_functions[*]-} ${preexec_functions[*]-} $1
  ) 2>/dev/null
  [[ "${PS1-}${PS0-}${PROMPT_COMMAND[*]-}$1$hooks" == *'133;'* ]]
}

# The last command of PROMPT_COMMAND. $1 is the exit status of the user's
# command, if the caller had to keep it.
_rampant_prompt() {
  builtin local code=${1:-$?}
  if [[ "$_rampant_ran" == 1 ]]; then
    _rampant_ran=0
    if [[ -t 2 ]]; then builtin printf '\e]133;D;%s\a' "$code" >&2; fi
  fi
  # The prompts name variables that aren't exported, so a shell that inherits
  # an exported PS1 sends nothing.
  builtin local a='\[${_rampant_a-}\]' b='\[${_rampant_b-}\]'
  builtin local c='${_rampant_c+${_rampant_c:(_rampant_ran=1)-1}}'
  PS1=${PS1-}
  PS1=${PS1//"$a"/}
  PS1=${PS1//"$b"/}
  if [[ -z "$_rampant_debug_trap" ]]; then
    PS0=${PS0-}
    PS0=${PS0//"$c"/}
  fi
  if builtin shopt -q promptvars; then
    # A backslash at the end would take the `\[` after it apart.
    if [[ "$PS1" == *\\ ]]; then b=; fi
    PS1=$a$PS1$b
    if [[ -z "$_rampant_debug_trap" ]]; then PS0=$c$PS0; fi
  fi
  _rampant_armed=1
}

# Marks a command where bash has no PS0 (before 4.4).
_rampant_start() {
  _rampant_ran=1
  if [[ -t 2 ]]; then builtin printf '%s' "$_rampant_c" >&2; fi
}

# Runs before every command there, and marks the first one after a prompt. $1 is $_, which the call so leaves as it was.
_rampant_debug() {
  builtin local code=$?
  if [[ -n "$_rampant_armed" && "$BASH_SUBSHELL" == 0 && -z "${COMP_LINE-}" ]]; then
    case $BASH_COMMAND in
      # An empty line: what runs is PROMPT_COMMAND.
      *_rampant_*) _rampant_armed= ;;
      *)
        _rampant_armed=
        _rampant_start
        ;;
    esac
  fi
  # The user's trap that follows sees the status; with extdebug, one other
  # than 0 from the last command of the trap would skip the user's command.
  if [[ "$_rampant_debug_trap" == user ]]; then builtin return "$code"; fi
  builtin return 0
}

if builtin shopt -qo posix; then
  builtin unset ENV
  if [[ -n "${RAMPANT_BASH_ENV+x}" ]]; then
    builtin export ENV="$RAMPANT_BASH_ENV"
    builtin unset RAMPANT_BASH_ENV
  fi
  builtin set +o posix
  # What POSIX mode set and doesn't put back.
  builtin shopt -u inherit_errexit 2>/dev/null
  if [[ "${HISTFILE-}" == "${HOME-}/.sh_history" && "$(builtin declare -p HISTFILE)" != "declare -"*x*" HISTFILE="* ]]; then
    HISTFILE=$HOME/.bash_history
  fi
fi

# A login shell started in the home directory names it as HOME does.
if ! builtin shopt -q login_shell && [[ -n "${HOME-}" && "$HOME" -ef . ]]; then
  PWD=$HOME
fi
if [[ -f /etc/profile && -r /etc/profile ]]; then
  builtin source /etc/profile
fi
if [[ -f ~/.bash_profile && -r ~/.bash_profile ]]; then
  builtin source ~/.bash_profile
elif [[ -f ~/.bash_login && -r ~/.bash_login ]]; then
  builtin source ~/.bash_login
elif [[ -f ~/.profile && -r ~/.profile ]]; then
  builtin source ~/.profile
fi

# $1 is the user's DEBUG trap, as `trap -p` prints it.
_rampant_install() {
  # Not in force while this runs. It has the trace attribute, without which
  # bash would put the trap back when it returns.
  builtin trap - DEBUG
  builtin local user="$1"
  if [[ -n "$user" ]]; then
    user=${user#trap -- }
    builtin eval "user=${user% DEBUG}"
  fi
  if _rampant_sent_already "$1"; then
    if [[ -n "$user" ]]; then builtin trap "$user" DEBUG; fi
    builtin unset -f _rampant_return _rampant_keep _rampant_sent_already _rampant_prompt _rampant_start _rampant_debug
    builtin return 0
  fi
  _rampant_a=$'\e]133;A\a'
  _rampant_b=$'\e]133;B\a'
  _rampant_c=$'\e]133;C\a'
  # Whether a command ran since the last prompt.
  _rampant_ran=0
  # Whether the next command is the first since the last prompt.
  _rampant_armed=
  # Set where bash has no PS0: `only`, or `user` if the user has a trap too.
  _rampant_debug_trap=
  if ((BASH_VERSINFO[0] < 4 || (BASH_VERSINFO[0] == 4 && BASH_VERSINFO[1] < 4))); then
    _rampant_debug_trap=only
  fi

  builtin local declared arrays=
  declared=$(builtin declare -p PROMPT_COMMAND 2>/dev/null)
  if ((BASH_VERSINFO[0] > 5 || (BASH_VERSINFO[0] == 5 && BASH_VERSINFO[1] >= 1))); then
    arrays=1
  fi
  if [[ -z "$arrays" && "${PROMPT_COMMAND[*]-}" == *__bp_* ]]; then
    # bash-preexec takes a command after its own in PROMPT_COMMAND for the
    # user's, and has hooks.
    precmd_functions+=(_rampant_prompt)
    if [[ -n "$_rampant_debug_trap" ]]; then preexec_functions+=(_rampant_start); fi
    if [[ -n "$user" ]]; then builtin trap "$user" DEBUG; fi
    builtin return 0
  fi
  if [[ -z "${PROMPT_COMMAND[*]-}" && -z "$_rampant_debug_trap" ]]; then
    PROMPT_COMMAND=_rampant_prompt
  elif [[ "$declared" == "declare -x"* ]]; then
    # A shell that inherits it runs it without the functions here.
    PROMPT_COMMAND='_rampant_code=$?
if [ -n "${_rampant_a-}" ]; then _rampant_return "$_rampant_code"; else (exit "$_rampant_code"); fi
'"$PROMPT_COMMAND"'
[ -z "${_rampant_a-}" ] || _rampant_prompt "$_rampant_code"'
  elif [[ -n "$arrays" ]]; then
    # Each element runs with the user's exit status.
    PROMPT_COMMAND+=(_rampant_prompt)
  else
    PROMPT_COMMAND='_rampant_keep
'"${PROMPT_COMMAND-}"'
_rampant_prompt "$_rampant_code"'
  fi

  if [[ -n "$user" ]]; then
    # The user's trap doesn't hear of the commands added above.
    user='case $BASH_COMMAND in *_rampant_*) ;; *)
'"$user"'
;; esac'
  fi
  if [[ -n "$_rampant_debug_trap" ]]; then
    if [[ -n "$user" ]]; then _rampant_debug_trap=user; fi
    user='_rampant_debug "$_"
'"$user"
  fi
  if [[ -n "$user" ]]; then builtin trap "$user" DEBUG; fi
}
builtin declare -ft _rampant_install

# As one command, since the user's DEBUG trap runs for each. A function
# without the trace attribute doesn't see that trap.
\_rampant_install "$(builtin trap -p DEBUG)"
builtin unset -f _rampant_install
