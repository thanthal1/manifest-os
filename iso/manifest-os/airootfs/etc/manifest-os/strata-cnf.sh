# ManifestOS strata — shell integration (PATH + command-not-found).
#
# NOTE: keep this in sync with `strata::cnf_handler_script` in src/strata.rs —
# the engine writes the same content to /etc/manifest-os/strata-cnf.sh on every
# install; this baked copy is what makes the *live* ISO session behave the same.
#
# Sourced by interactive bash/zsh. Does two things: puts exposed foreign-distro
# binaries (/strata/.bin) on PATH, and offers to add a stratum when an
# uninstalled package manager is typed.
case ":$PATH:" in
  *:/strata/.bin:*) ;;
  *) PATH="/strata/.bin:$PATH"; export PATH ;;
esac
__manifest_cnf() {
  cmd=$1
  if [ "$cmd" = paru ]; then
    printf '\n%s is not installed — it is the AUR helper.\n' "$cmd" >&2
    if [ -t 0 ] && [ -t 2 ]; then
      printf 'Install paru now? (uses a cached build if present, else ~20-30 min source build) [y/N] ' >&2
      read -r __r
      case $__r in
        [yY]|[yY][eE][sS])
          manifest paru || return $?
          hash -r 2>/dev/null
          "$@"
          return $?
          ;;
      esac
    fi
    printf 'Install it with:  manifest paru   (no sudo — it builds paru as you, escalates itself)\n' >&2
    return 127
  fi
  if [ "$cmd" = waydroid ] || [ "$cmd" = android-install ]; then
    printf '\n%s is not set up — Android apps run via Waydroid.\n' "$cmd" >&2
    if [ -t 0 ] && [ -t 2 ]; then
      printf 'Set up Android (Waydroid) now? [y/N] ' >&2
      read -r __r
      case $__r in
        [yY]|[yY][eE][sS])
          manifest android || return $?
          hash -r 2>/dev/null
          "$@"
          return $?
          ;;
      esac
    fi
    printf 'Set it up with:  manifest android   (no sudo — it escalates itself)\n' >&2
    return 127
  fi
  case $cmd in
    apt|apt-get|apt-cache|dpkg|dpkg-query|add-apt-repository) distro=debian ;;
    dnf|dnf5|yum|rpm|rpm2cpio) distro=fedora ;;
    apk) distro=alpine ;;
    *)
      # Having this hook turns off the shell's own message, so give it here.
      if [ -n "${ZSH_VERSION-}" ]; then
        printf 'zsh: command not found: %s\n' "$cmd" >&2
      else
        printf 'bash: %s: command not found\n' "$cmd" >&2
      fi
      return 127
      ;;
  esac
  printf '\n%s is not installed — it comes from %s.\n' "$cmd" "$distro" >&2
  if [ -t 0 ] && [ -t 2 ]; then
    printf 'Add a %s stratum and put %s on your PATH? [y/N] ' "$distro" "$cmd" >&2
    read -r __r
    case $__r in
      [yY]|[yY][eE][sS])
        sudo manifest strata add "$distro" --expose "$cmd" || return $?
        case ":$PATH:" in *:/strata/.bin:*) ;; *) PATH="/strata/.bin:$PATH"; export PATH ;; esac
        hash -r 2>/dev/null
        "$@"
        return $?
        ;;
    esac
  fi
  printf 'Add it with:  sudo manifest strata add %s --expose %s\n' "$distro" "$cmd" >&2
  return 127
}
command_not_found_handle() { __manifest_cnf "$@"; }
command_not_found_handler() { __manifest_cnf "$@"; }
