# Fish completion for sheetah-tui.

complete -c sheetah-tui -f -n '__fish_use_subcommand' -a commands -d 'List shared palette commands'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a workspace -d 'Show, create, or switch the active workspace'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a backends -d 'List and manage workspace backends'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a tables -d 'List stored tables'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a show -d 'Print a table as CSV'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a new -d 'Create a table'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a delete -d 'Delete a table'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a import -d 'Import a CSV file'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a export -d 'Export a table to CSV'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a undo -d 'Undo the last spreadsheet change'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a redo -d 'Redo the last undone spreadsheet change'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a notes -d 'List, show, and search vault notes'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a completions -d 'Print shell completion'
complete -c sheetah-tui -f -n '__fish_use_subcommand' -a help -d 'Show help'

set -l sheetah_tui_tables 'sheetah-tui tables 2>/dev/null | cut -f1,2'

complete -c sheetah-tui -f -n '__fish_seen_subcommand_from show delete' -a "($sheetah_tui_tables)"
complete -c sheetah-tui -f -n '__fish_seen_subcommand_from export; and test (count (commandline -opc)) -eq 2' -a "($sheetah_tui_tables)"

complete -c sheetah-tui -n '__fish_seen_subcommand_from import' -a '(__fish_complete_suffix .csv)'
complete -c sheetah-tui -n '__fish_seen_subcommand_from export; and test (count (commandline -opc)) -eq 3' -a '(__fish_complete_path)'

complete -c sheetah-tui -f -n '__fish_seen_subcommand_from workspace; and test (count (commandline -opc)) -eq 2' -a 'show create switch'
complete -c sheetah-tui -n '__fish_seen_subcommand_from workspace; and test (count (commandline -opc)) -eq 3' -a '(__fish_complete_directories)'

complete -c sheetah-tui -f -n '__fish_seen_subcommand_from completions' -a 'bash zsh fish powershell'
