# PowerShell completion for sheetah-tui.

$script:SheetahTuiCommands = @(
    'commands',
    'workspace',
    'backends',
    'tables',
    'show',
    'new',
    'delete',
    'import',
    'export',
    'undo',
    'redo',
    'notes',
    'completions',
    'help'
)

Register-ArgumentCompleter -Native -CommandName 'sheetah-tui' -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)

    $tokens = @($commandAst.CommandElements | ForEach-Object { $_.ToString() })
    $command = if ($tokens.Count -gt 1) { $tokens[1] } else { '' }
    $prefix = if ($null -eq $wordToComplete) { '' } else { $wordToComplete }

    function Complete-Values([string[]]$values) {
        $values |
            Where-Object { $_ -like "$prefix*" } |
            ForEach-Object {
                [System.Management.Automation.CompletionResult]::new($_, $_, 'ParameterValue', $_)
            }
    }

    function Complete-Tables {
        sheetah-tui tables 2>$null |
            ForEach-Object {
                $parts = $_ -split "`t", 2
                if ($parts.Count -ge 1 -and $parts[0]) { $parts[0] }
                if ($parts.Count -ge 2 -and $parts[1]) { $parts[1] }
            } |
            Complete-Values
    }

    if ($tokens.Count -le 1 -or ($tokens.Count -eq 2 -and -not $command)) {
        Complete-Values $script:SheetahTuiCommands
        return
    }

    switch ($command) {
        'show' {
            if ($tokens.Count -eq 2) { Complete-Tables }
        }
        'delete' {
            if ($tokens.Count -eq 2) { Complete-Tables }
        }
        'import' {
            if ($tokens.Count -eq 2) {
                [System.Management.Automation.CompletionCompleters]::CompleteFilename($prefix) |
                    Where-Object { $_.CompletionText -like '*.csv' -or $_.CompletionText -like '*.CSV' }
            }
        }
        'export' {
            if ($tokens.Count -eq 2) { Complete-Tables }
            elseif ($tokens.Count -eq 3) { [System.Management.Automation.CompletionCompleters]::CompleteFilename($prefix) }
        }
        'workspace' {
            if ($tokens.Count -eq 2) { Complete-Values @('show', 'create', 'switch') }
            elseif ($tokens.Count -eq 3 -and ($tokens[2] -eq 'create' -or $tokens[2] -eq 'switch')) {
                [System.Management.Automation.CompletionCompleters]::CompleteFilename($prefix)
            }
        }
        'completions' {
            if ($tokens.Count -eq 2) { Complete-Values @('bash', 'zsh', 'fish', 'powershell') }
        }
    }
}
