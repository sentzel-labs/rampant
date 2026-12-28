# Marks prompts and commands with OSC 133 in the zsh of a Rampant terminal.
#
# rampantd starts zsh with ZDOTDIR naming the directory this file is in as
# `.zshenv`. It puts ZDOTDIR back before anything else, so zsh reads all of
# the user's files from where it always does, and adds its hooks after the
# user's own .zshenv ran. Everything the hooks define starts with `_rampant_`,
# and nothing is exported.

if [[ -n "${RAMPANT_ZDOTDIR+x}" ]]; then
  'builtin' 'export' ZDOTDIR="$RAMPANT_ZDOTDIR"
  'builtin' 'unset' 'RAMPANT_ZDOTDIR'
else
  'builtin' 'unset' 'ZDOTDIR'
fi

# One command, so zsh has parsed it all before the user's .zshenv can define
# an alias or set an option that changes how it reads.
{
  if [[ -r "${ZDOTDIR-$HOME}/.zshenv" ]]; then
    'builtin' 'source' '--' "${ZDOTDIR-$HOME}/.zshenv"
  fi
} always {
  if [[ -o 'interactive' && -z "${_rampant_ran+x}" ]]; then

    _rampant_install() {
      builtin emulate -L zsh
      # From 5.10 on, and in its test versions 5.9.9xx, zsh sends the marks
      # itself.
      if [[ "$ZSH_VERSION" != 5.[1-9](|[^0-9]*) || "$ZSH_VERSION" == 5.9.9[0-9][0-9]* ]]; then
        builtin unfunction -m '_rampant_*'
        builtin return 0
      fi
      # Whether a command ran since the last prompt.
      builtin typeset -gi _rampant_ran=0
      # Whether something replaces the prompt after our hook, or later. The
      # marks are then sent around it instead of in it.
      builtin typeset -gi _rampant_around=0
      builtin typeset -ga precmd_functions preexec_functions
      precmd_functions=(_rampant_end $precmd_functions _rampant_prompt)
      preexec_functions=(_rampant_preexec $preexec_functions)
    }

    # Whether the user's setup sends the marks. Looked at once, at the first
    # prompt, when that setup is complete.
    _rampant_sent_already() {
      [[ "${POWERLEVEL9K_TERM_SHELL_INTEGRATION-}" == true ]] && builtin return 0
      (( ${+ITERM_SHELL_INTEGRATION_INSTALLED} )) && builtin return 0
      [[ "${PS1-}" == *'133;'* ]] && builtin return 0
      builtin local hook
      for hook in precmd preexec $precmd_functions $preexec_functions; do
        # powerlevel10k's hooks can send them, but don't unless told to above.
        [[ "$hook" != (_rampant_*|_p9k_*) && "${functions[$hook]-}" == *'133;'* ]] &&
          builtin return 0
      done
      builtin return 1
    }

    # Takes the marks out of the prompt, unless something replaced it.
    _rampant_unmark() {
      (( ${+_rampant_ps1} )) || builtin return 0
      if [[ "${PS1-}" == "$_rampant_marked" ]]; then
        PS1=$_rampant_ps1
      else
        _rampant_around=1
      fi
      builtin unset _rampant_ps1 _rampant_marked
    }

    # The first precmd hook: what the others print isn't the command's.
    _rampant_end() {
      builtin local -i code=$?
      builtin emulate -L zsh
      # Plugins call the hooks from a widget to draw a new prompt.
      builtin zle && builtin return 0
      if (( ! ${+_rampant_checked} )); then
        builtin typeset -g _rampant_checked=1
        if _rampant_sent_already; then
          precmd_functions=(${precmd_functions:#_rampant_*})
          preexec_functions=(${preexec_functions:#_rampant_*})
          builtin unset _rampant_ran _rampant_around _rampant_checked
          builtin unfunction -m '_rampant_*'
          builtin return 0
        fi
        # It draws its prompt anew each time, from a hook it keeps last.
        (( ${+functions[_p9k_precmd]} )) && _rampant_around=1
      fi
      _rampant_unmark
      if (( _rampant_ran )); then
        _rampant_ran=0
        [[ -t 1 ]] && builtin print -n "\e]133;D;${code}\a"
      fi
      # Startup files that assign the array drop the hooks in it.
      (( ${preexec_functions[(Ie)_rampant_preexec]} )) ||
        preexec_functions=(_rampant_preexec $preexec_functions)
      builtin return 0
    }

    # The last precmd hook, unless another insists: the prompt is what the
    # others made it.
    _rampant_prompt() {
      builtin local percent=
      [[ -o prompt_percent ]] && percent=1
      builtin emulate -L zsh -o extended_glob
      builtin zle && builtin return 0
      if [[ -z "$percent" ]] || (( _rampant_around )); then
        [[ -t 1 ]] && builtin print -n '\e]133;A\a'
        if (( ! ${+_rampant_hooked} )); then
          builtin typeset -g _rampant_hooked=1
          builtin autoload -Uz add-zle-hook-widget 2>/dev/null &&
            add-zle-hook-widget line-init _rampant_line_init 2>/dev/null
        fi
        builtin return 0
      fi
      [[ "${precmd_functions[-1]}" == _rampant_prompt ]] ||
        precmd_functions=(${precmd_functions:#_rampant_prompt} _rampant_prompt)
      # In the prompt, so that they are sent again when zsh redraws it.
      builtin typeset -g _rampant_ps1="${PS1-}"
      builtin local ps1="$_rampant_ps1"
      # zsh ignores an odd `%` at the end, which would escape what follows.
      [[ "$ps1" == (|*[^%])%(%%)# ]] && ps1=${ps1%\%}
      PS1=$'%{\e]133;A\a%}'"$ps1"$'%{\e]133;B\a%}'
      builtin typeset -g _rampant_marked="$PS1"
      builtin return 0
    }

    # Runs once zsh has drawn the prompt, when the marks aren't in it.
    _rampant_line_init() {
      builtin emulate -L zsh
      (( ${+_rampant_ps1} )) || builtin print -n '\e]133;B\a'
      builtin return 0
    }

    _rampant_preexec() {
      builtin emulate -L zsh
      _rampant_unmark
      _rampant_ran=1
      [[ -t 1 ]] && builtin print -n '\e]133;C\a'
      (( ${precmd_functions[(Ie)_rampant_end]} )) ||
        precmd_functions=(_rampant_end ${precmd_functions:#_rampant_prompt} _rampant_prompt)
      builtin return 0
    }

    _rampant_install
    (( ${+functions[_rampant_install]} )) && 'builtin' 'unfunction' '_rampant_install'
  fi
}
