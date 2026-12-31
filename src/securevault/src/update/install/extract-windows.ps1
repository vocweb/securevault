param([Parameter(Mandatory=$true)][string]$Archive,[Parameter(Mandatory=$true)][string]$Destination,[Parameter(Mandatory=$true)][UInt64]$Limit)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.IO.Compression.FileSystem
$zip=[IO.Compression.ZipFile]::OpenRead($Archive)
try {
 $names=New-Object 'Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
 [UInt64]$total=0
 foreach($e in $zip.Entries){
  $name=$e.FullName.Replace('\','/')
  if(($e.ExternalAttributes -band 0x400) -ne 0 -or (($e.ExternalAttributes -shr 16) -band 0xF000) -eq 0xA000){throw 'Link entry'}
  if($name -eq 'SecureVault/' -and $e.Length -eq 0){if(!$names.Add($name)){throw 'Duplicate directory'};continue}
  if($name -notmatch '^SecureVault/[^/]+$' -or $name -match '[:\x00-\x1f]' -or $name.Split('/') -contains '..' -or $name -match '[. ]$' -or !$names.Add($name)){throw 'Invalid entry'}
  if($e.Length -lt 0 -or [UInt64]$e.Length -gt ($Limit-$total)){throw 'Size limit'}
  $total += [UInt64]$e.Length
 }
 if($total -ne $Limit){throw 'Size mismatch'}
 [IO.Directory]::CreateDirectory((Join-Path $Destination 'SecureVault')) | Out-Null
 foreach($e in $zip.Entries){
  if($e.FullName.Replace('\','/') -eq 'SecureVault/'){continue}
  $path=Join-Path $Destination $e.FullName
  $output=New-Object IO.FileStream($path,[IO.FileMode]::CreateNew,[IO.FileAccess]::Write,[IO.FileShare]::None)
  $input=$e.Open()
  try{$input.CopyTo($output);$output.Flush($true)}finally{$input.Dispose();$output.Dispose()}
 }
} finally {$zip.Dispose()}
