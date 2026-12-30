# shellcheck shell=bash
# shared_features [CARGO_ARG]...: sets `shared` to the arguments that select
# rampant-check-features too, if the given ones select packages.
# scripts/nextest.py does the same; that crate's Cargo.toml says why.
shared_features() {
  local arg package next='' selects=''
  shared=()
  for arg in "$@"; do
    package=
    if [[ -n $next ]]; then
      package=$arg next=
    else
      case $arg in
        --) break ;;
        -p | --package) next=1 ;;
        --package=*) package=${arg#*=} ;;
        -p*) package=${arg#-p} ;;
      esac
    fi
    [[ -n $package ]] || continue
    selects=1
    [[ $package != rampant-check-features ]] || return 0
  done
  # shellcheck disable=SC2034 # for the caller
  [[ -z $selects ]] || shared=(-p rampant-check-features)
}
