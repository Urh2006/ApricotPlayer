# Run a local Rust build or test with the Google desktop client registered for
# this platform. Plaintext is never written to disk or printed to the terminal.
[CmdletBinding()]
param(
    [ValidateSet('windows', 'macos')]
    [string]$Platform = 'windows',
    [Parameter(Mandatory)]
    [scriptblock]$Command
)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Security
$root = Join-Path $PSScriptRoot '..\local-dist\apricot-sync'
$path = Join-Path $root "$Platform.dpapi"
$entropy = [Text.Encoding]::UTF8.GetBytes('ApricotPlayer desktop OAuth v1')
$originalId = $env:APRICOT_GOOGLE_CLIENT_ID
$originalSecret = $env:APRICOT_GOOGLE_CLIENT_SECRET
$plain = $null
try {
    $plain = [Security.Cryptography.ProtectedData]::Unprotect(
        [IO.File]::ReadAllBytes($path), $entropy, 'CurrentUser'
    )
    $client = ([Text.Encoding]::UTF8.GetString($plain) | ConvertFrom-Json).installed
    if ($client.project_id -ne 'apricotplayer' -or
        !$client.client_id.EndsWith('.apps.googleusercontent.com') -or
        !$client.client_secret) {
        throw 'Invalid Google desktop client configuration'
    }
    $env:APRICOT_GOOGLE_CLIENT_ID = $client.client_id
    $env:APRICOT_GOOGLE_CLIENT_SECRET = $client.client_secret
    & $Command
} finally {
    $env:APRICOT_GOOGLE_CLIENT_ID = $originalId
    $env:APRICOT_GOOGLE_CLIENT_SECRET = $originalSecret
    if ($plain) { [Array]::Clear($plain, 0, $plain.Length) }
    $client = $null
}
