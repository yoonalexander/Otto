# Runs Otto's verification gates. Never runs real-input integration tests.
# Usage: powershell -ExecutionPolicy Bypass -File scripts\check.ps1
$ErrorActionPreference = 'Continue'   # native stderr (warnings/progress) is not a failure
Set-Location (Split-Path -Parent $PSScriptRoot)

$steps = @(
    @('cargo', 'fmt', '--all', '--', '--check'),
    @('cargo', 'check', '--all-targets', '--all-features'),
    @('cargo', 'clippy', '--all-targets', '--all-features', '--', '-D', 'warnings'),
    @('cargo', 'test'),
    @('cargo', 'test', '--all-features'),   # real-input tests are #[ignore]d and are not run here
    @('cargo', 'build', '--release')
)

foreach ($step in $steps) {
    Write-Host ">> $($step -join ' ')"
    & $step[0] $step[1..($step.Length - 1)]
    if ($LASTEXITCODE -ne 0) {
        Write-Host "FAILED (exit $LASTEXITCODE): $($step -join ' ')" -ForegroundColor Red
        exit $LASTEXITCODE
    }
}
Write-Host 'All checks passed.' -ForegroundColor Green
exit 0
