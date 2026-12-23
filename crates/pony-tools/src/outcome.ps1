# Runs after each command. Sets the exit code, and says what PowerShell would keep to itself. Lines
# that start with # are not sent. All names start with $Pony, as they share the command's scope.
$PonyOk = $? -and -not $PonyStopped
$PonyCode = $LASTEXITCODE
$PonyNotes = @()
if ($PonyOk) { $PonyExit = 0 } elseif ($PonyCode) { $PonyExit = $PonyCode }
elseif ($PonyCode -eq 0 -and $Error.Count -and $Error[0].FullyQualifiedErrorId -like 'NativeCommandError*') { $PonyExit = 0 }
else { $PonyExit = 1 }
try {
$PonyErrors = @($Error | Where-Object { $_.InvocationInfo -and $_.FullyQualifiedErrorId -notlike 'NativeCommandError*' })
$PonyTree = $MyInvocation.MyCommand.ScriptBlock.Ast
$PonyMine = @()
foreach ($PonyItem in $PonyTree.EndBlock.Statements) { if ($PonyItem.Extent.Text -like '$PonyOk = *') { break }; $PonyMine += $PonyItem }
$PonyLast = $PonyMine[-1]
$PonyCalls = @($PonyTree.FindAll({ param($PonyNode) $PonyNode -is [Management.Automation.Language.CommandAst] }, $true) | Where-Object { $_.Extent.StartOffset -lt $PonyLast.Extent.EndOffset })
# Whether a command was told to keep its errors to itself.
$PonyQuiet = {
param($PonyCall)
for ($PonyAt = 1; $PonyAt -lt $PonyCall.CommandElements.Count; $PonyAt++) {
$PonyOption = $PonyCall.CommandElements[$PonyAt]
if ($PonyOption -is [Management.Automation.Language.CommandParameterAst] -and $PonyOption.ParameterName -match '^(ea|errora\w*)$') {
$PonyValue = $PonyOption.Argument
if (-not $PonyValue) { $PonyValue = $PonyCall.CommandElements[$PonyAt + 1] }
if ('SilentlyContinue', 'Ignore', '0', '4' -contains ([string]$PonyValue).Trim([char]39, [char]34)) { return $true }
}
}
foreach ($PonyTo in $PonyCall.Redirections) { if ($PonyTo -is [Management.Automation.Language.FileRedirectionAst] -and 'Error', 'All' -contains $PonyTo.FromStream -and [string]$PonyTo.Location -eq '$null') { return $true } }
$false
}
# Whether a command is a program or a script file, which have an exit code.
$PonyIsProgram = {
param($PonyCall)
$PonyName = $PonyCall.GetCommandName()
if (-not $PonyName) { return $true }
$PonyFound = Get-Command -Name $PonyName -ErrorAction Ignore | Select-Object -First 1
[bool]($PonyFound -and 'Application', 'ExternalScript' -contains $PonyFound.CommandType)
}
$PonyAllQuiet = 'SilentlyContinue', 'Ignore' -contains $ErrorActionPreference
$PonyIgnored = @()
$PonyShown = 0
foreach ($PonyItem in $PonyErrors) {
$PonyAt = $PonyItem.InvocationInfo
$PonyCall = @($PonyCalls | Where-Object { $_.Extent.StartLineNumber -eq $PonyAt.ScriptLineNumber -and $_.Extent.StartColumnNumber -eq $PonyAt.OffsetInLine })[0]
$PonyLine = $PonyAt.ScriptLineNumber
$PonyInLast = ($PonyLine -gt $PonyLast.Extent.StartLineNumber -or ($PonyLine -eq $PonyLast.Extent.StartLineNumber -and $PonyAt.OffsetInLine -ge $PonyLast.Extent.StartColumnNumber)) -and $PonyLine -le $PonyLast.Extent.EndLineNumber
if ($PonyAllQuiet -or ($PonyCall -and (& $PonyQuiet $PonyCall))) {
if (($PonyInLast -and -not $PonyOk) -or $PonyItem.CategoryInfo.Category -ne 'ObjectNotFound') { $PonyIgnored += $PonyItem }
} elseif ($PonyInLast) { $PonyShown++ }
}
if (-not $PonyOk -and -not $PonyStopped) {
$PonyLastCalls = @($PonyCalls | Where-Object { $_.Extent.StartOffset -ge $PonyLast.Extent.StartOffset })
$PonyProgram = @($PonyLastCalls | Where-Object { & $PonyIsProgram $_ }).Count
if (-not $PonyProgram) {
# An older exit code has nothing to do with this.
$PonyExit = 1
# In a && b, b did not run then.
$PonyIsChain = $PonyLast.GetType().Name -eq 'PipelineChainAst'
if (-not $PonyShown -and -not $PonyIsChain -and ($PonyAllQuiet -or @($PonyLastCalls | Where-Object { & $PonyQuiet $_ }).Count)) { $PonyExit = 0 }
} elseif ($PonyShown -and -not $PonyCode) { $PonyExit = 1 }
elseif ($PonyCode -eq -1 -and -not $PonyShown -and $PonyLast.Extent.Text -match '\|\s*select(-object)?\s[^|]*-f(i|ir|irs|irst)?\s*:?\s*\d') {
$PonyExit = 0
$PonyNotes += '[Select-Object stopped the program once it had enough lines, so the program did not finish, and there may be more output.]'
}
}
# PowerShell does not wait for a program with a window, unless its output goes into a pipe.
if ($null -eq $PonyCode) {
foreach ($PonyItem in $PonyMine) {
if ($PonyItem -isnot [Management.Automation.Language.PipelineAst] -or $PonyItem.PipelineElements.Count -ne 1) { continue }
$PonyCall = $PonyItem.PipelineElements[0]
if ($PonyCall -isnot [Management.Automation.Language.CommandAst] -or $PonyCall.GetCommandName() -notmatch '^[^-]+$|[\\/.]') { continue }
$PonyFound = Get-Command -Name $PonyCall.GetCommandName() -ErrorAction Ignore | Select-Object -First 1
if ($PonyFound.CommandType -eq 'Application' -and $PonyFound.Name -like '*.exe' -and -not $PonyShown) {
$PonyNotes += '[PowerShell did not wait for ' + $PonyFound.Name + ', because it is a program with a window. Its output and exit code are not known. To wait for it, send its output into a pipe, such as | Out-String.]'
}
}
}
if ($PonyIgnored.Count) {
$PonyTexts = @($PonyIgnored | ForEach-Object { $PonyText = ([string]$_.Exception.Message -split '[\r\n]')[0]; if ($PonyText.Length -gt 200) { $PonyText.Substring(0, 200) + '...' } else { $PonyText } } | Select-Object -Unique -First 2)
$PonyWhat = if ($PonyIgnored.Count -eq 1) { '1 error' } else { [string]$PonyIgnored.Count + ' errors' }
$PonyNotes += '[Ignored ' + $PonyWhat + ', as the command asked: ' + ($PonyTexts -join ' / ') + ']'
}
} catch { }
