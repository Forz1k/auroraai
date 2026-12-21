# Interactive QA. Print only our own client area with a disposable DB.
param([switch]$Video)
$ErrorActionPreference='Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing.Primitives -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class AuroraWindow {
 [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr h,IntPtr dc,int f);
 [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h,out System.Drawing.Rectangle r);
 [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h,uint msg,int w,int l);
 [DllImport("user32.dll")] public static extern IntPtr SetThreadDpiAwarenessContext(IntPtr c);
}
'@
$old=[AuroraWindow]::SetThreadDpiAwarenessContext([IntPtr](-4))
$before=$env:AURORA_HOME
$oldModel=$env:AURORA_MODEL
$base=Join-Path $PSScriptRoot '../target/v2/proof'
New-Item $base -ItemType Directory -Force | Out-Null
$env:AURORA_HOME=Join-Path $base ([guid]::NewGuid().ToString())
$env:AURORA_MODEL='qwen2.5:1.5b'
try {
 $app=Start-Process -FilePath "$PSScriptRoot/../target/release/aurora-desktop.exe" -PassThru
 for($i=0;$i -lt 240;$i++){
  $app.Refresh()
  if($app.HasExited){throw "Desktop exit $($app.ExitCode)"}
  if($app.MainWindowTitle -eq 'Aurora AI' -and $app.Responding){break}
  Start-Sleep -Milliseconds 100
 }
 $h=$app.MainWindowHandle
 if(!$h -or $app.MainWindowTitle -ne 'Aurora AI'){throw 'Window unavailable'}
 Start-Sleep -Seconds 2
 $rect=New-Object System.Drawing.Rectangle
 [void][AuroraWindow]::GetClientRect($h,[ref]$rect)
 $bmp=[Drawing.Bitmap]::new($rect.Width,$rect.Height)
 $g=[Drawing.Graphics]::FromImage($bmp)
 function Click-AuroraControl([int]$x,[int]$y){
  $pos=([int]($y*$rect.Height/690) -shl 16) + [int]($x*$rect.Width/960)
  foreach($m in 512,513,514){
   [void][AuroraWindow]::PostMessageW($h,$m,[int]($m -eq 513),$pos)
   Start-Sleep -Milliseconds 40
  }
 }
 $frames=if($Video){50}else{1}
 for($i=0;$i -lt $frames;$i++){
  $app.Refresh()
  if($app.HasExited -or $app.MainWindowHandle -ne $h){throw 'Window changed'}
  if($i -eq 8){Click-AuroraControl 90 226}
  if($i -eq 21){Click-AuroraControl 90 269}
  if($i -eq 34){Click-AuroraControl 90 355}
  $dc=$g.GetHdc()
  try{if(![AuroraWindow]::PrintWindow($h,$dc,3)){throw 'Capture failed'}}finally{$g.ReleaseHdc($dc)}
  $bmp.Save(("$base/{0:D3}.png" -f $i),[Drawing.Imaging.ImageFormat]::Png)
  Start-Sleep -Milliseconds 120
 }
 $g.Dispose()
 $bmp.Dispose()
}finally{
 if($app -and !$app.HasExited){$null=$app.CloseMainWindow();$null=$app.WaitForExit(5000)}
 $env:AURORA_HOME=$before
 $env:AURORA_MODEL=$oldModel
 [void][AuroraWindow]::SetThreadDpiAwarenessContext($old)
}
