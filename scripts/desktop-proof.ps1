# Interactive QA. Print only our own client area with a disposable DB.
param([switch]$Video)
$ErrorActionPreference='Stop'
. "$PSScriptRoot/owned-window-qa.ps1"
Add-Type -AssemblyName System.Drawing
if(-not ('AuroraProofV1' -as [type])){
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class AuroraProofV1 {
 [StructLayout(LayoutKind.Sequential)] public struct ClientRect { public int Left,Top,Right,Bottom; }
 [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h,IntPtr dc,int f);
 [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h,out ClientRect r);
 [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
}
'@
}
$old=[AuroraProofV1]::SetThreadDpiAwarenessContext([IntPtr](-4))
$before=$env:AURORA_HOME
$oldModel=$env:AURORA_MODEL
$base=Join-Path (Join-Path $PSScriptRoot '../target/v2/proof') ([guid]::NewGuid().ToString())
New-Item $base -ItemType Directory -Force | Out-Null
$env:AURORA_HOME=Join-Path $base ([guid]::NewGuid().ToString())
$env:AURORA_MODEL='qwen2.5:1.5b'
$problem=$null; $closeError=$null
$app=$null; $owned=$null; $bmp=$null; $g=$null
$exe=[IO.Path]::GetFullPath("$PSScriptRoot/../target/release/aurora-desktop.exe")
try {
 $app=Start-Process -FilePath $exe -PassThru
 $owned=New-AuroraQaIdentity $app $exe
 $h=Wait-AuroraQaWindow $owned
 Start-Sleep -Seconds 2
 $rect=New-Object 'AuroraProofV1+ClientRect'
 if(![AuroraProofV1]::GetClientRect($h,[ref]$rect) -or $rect.Right -le 0 -or $rect.Bottom -le 0 -or $rect.Right -gt 8192 -or $rect.Bottom -gt 8192){throw 'Client dimensions unavailable/outside QA limit'}
 $bmp=[Drawing.Bitmap]::new($rect.Right,$rect.Bottom)
 $g=[Drawing.Graphics]::FromImage($bmp)
 # Capture only. Coordinates from the V2 layout do not identify controls in newer versions.
 $frames=if($Video){50}else{1}
 for($i=0;$i -lt $frames;$i++){
  $app.Refresh()
  if($app.HasExited -or [AuroraQaWindowsV1]::Read($owned.Id).Root -ne $h){throw 'Window changed'}
  $dc=$g.GetHdc()
  try{if(![AuroraProofV1]::PrintWindow($h,$dc,3)){throw 'Capture failed'}}finally{$g.ReleaseHdc($dc)}
  $bmp.Save(("$base/{0:D3}.png" -f $i),[Drawing.Imaging.ImageFormat]::Png)
  Start-Sleep -Milliseconds 120
 }
}catch{ $problem=$_.Exception.Message }
finally{
 try {if($owned){Stop-AuroraQaWindow $owned}}
 catch{ $closeError=$_.Exception.Message }
 finally {
   if($g){$g.Dispose()}; if($bmp){$bmp.Dispose()}; if($app){$app.Dispose()}
   $env:AURORA_HOME=$before
   $env:AURORA_MODEL=$oldModel
   [void][AuroraProofV1]::SetThreadDpiAwarenessContext($old)
 }
}
if($problem -or $closeError){throw "Desktop proof: capture=[$problem]; close=[$closeError]"}
