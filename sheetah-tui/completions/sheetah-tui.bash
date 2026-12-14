# Bash completion for sheetah-tui.
_sheetah_tui() {
    local cur prev command
    cur="${COMP_WORDS[COMP_CWORD]}"
    prev="${COMP_WORDS[COMP_CWORD-1]}"
    command="${COMP_WORDS[1]:-}"
    commands="commands workspace backends tables show new delete import export undo redo notes completions help"

    COMPREPLY=()
    if (( COMP_CWORD == 1 )); then
        mapfile -t COMPREPLY < <(compgen -W "${commands}" -- "${cur}")
        return 0
    fi

    _sheetah_tui_complete_tables() {
        local id name
        while IFS=$'\t' read -r id name; do
            if [[ -n "${id}" && "${id}" == "${cur}"* ]]; then
                COMPREPLY+=("${id}")
            fi
            if [[ -n "${name}" && "${name}" == "${cur}"* ]]; then
                COMPREPLY+=("${name}")
            fi
        done < <(sheetah-tui tables 2>/dev/null)
    }

    case "${command}" in
        show)
            if (( COMP_CWORD == 2 )); then
                _sheetah_tui_complete_tables
            fi
            ;;
        delete)
            if (( COMP_CWORD == 2 )); then
                _sheetah_tui_complete_tables
            fi
            ;;
        import)
            if (( COMP_CWORD == 2 )); then
                if declare -F _filedir >/dev/null; then
                    _filedir csv
                else
                    mapfile -t COMPREPLY < <(compgen -f -- "${cur}")
                fi
            fi
            ;;
        export)
            if (( COMP_CWORD == 2 )); then
                _sheetah_tui_complete_tables
            elif (( COMP_CWORD == 3 )); then
                if declare -F _filedir >/dev/null; then
                    _filedir
                else
                    mapfile -t COMPREPLY < <(compgen -f -- "${cur}")
                fi
            fi
            ;;
        workspace)
            if (( COMP_CWORD == 2 )); then
                mapfile -t COMPREPLY < <(compgen -W "show create switch" -- "${cur}")
            elif (( COMP_CWORD == 3 )); then
                case "${prev}" in
                    create|switch)
                        if declare -F _filedir >/dev/null; then
                            _filedir -d
                        else
                            mapfile -t COMPREPLY < <(compgen -d -- "${cur}")
                        fi
                        ;;
                esac
            fi
            ;;
        completions)
            if (( COMP_CWORD == 2 )); then
                mapfile -t COMPREPLY < <(compgen -W "bash zsh fish powershell" -- "${cur}")
            fi
            ;;
    esac
}

complete -F _sheetah_tui sheetah-tui
