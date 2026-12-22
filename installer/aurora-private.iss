#ifndef PayloadDir
  #error Missing verified payload directory
#endif
#ifndef OutputRoot
  #error Missing output directory
#endif

[Setup]
AppId={{AA87B3BB-0758-494B-B1D5-CC87E9837109}
AppName=Aurora AI Private
AppVersion=9.1.0
AppPublisher=Aurora AI project (private QA)
DefaultDirName={localappdata}\Programs\AuroraAI.Private
UsePreviousAppDir=no
DisableDirPage=yes
DisableProgramGroupPage=yes
PrivilegesRequired=lowest
ArchitecturesAllowed=x64os
ArchitecturesInstallIn64BitMode=x64os
MinVersion=10.0.19045
OutputDir={#OutputRoot}
OutputBaseFilename=Aurora-Private-Setup-V9.1-x64
Compression=lzma2/fast
SolidCompression=yes
CloseApplications=no
RestartApplications=no
AlwaysRestart=no
AllowCancelDuringInstall=yes
UninstallDisplayIcon={app}\aurora-desktop.exe
SetupLogging=no
WizardStyle=modern

[Files]
Source: "{#PayloadDir}\*"; DestDir: "{app}"; Flags: ignoreversion recursesubdirs createallsubdirs

[Icons]
Name: "{userprograms}\Aurora AI Private\Aurora AI"; Filename: "{app}\aurora-desktop.exe"; WorkingDir: "{app}"

[Code]
type
  TFileInfo = record
    Attributes, CreateLow, CreateHigh, AccessLow, AccessHigh, WriteLow, WriteHigh,
    Serial, SizeHigh, SizeLow, Links, IndexHigh, IndexLow: LongWord;
  end;

var
  Gate: THandle;
  Seen: Integer;

function Attr(Name: String): LongWord;
  external 'GetFileAttributesW@kernel32.dll stdcall';
function OpenGate(Name: String; Access, Share: LongWord; Security: THandle;
  OpenMode, Flags: LongWord; Template: THandle): THandle;
  external 'CreateFileW@kernel32.dll stdcall';
function Shut(Handle: THandle): Boolean;
  external 'CloseHandle@kernel32.dll stdcall';
function SizeOfGate(Handle: THandle; var High: LongWord): LongWord;
  external 'GetFileSize@kernel32.dll stdcall';

function FileInfo(Handle: THandle; var Info: TFileInfo): Boolean;
  external 'GetFileInformationByHandle@kernel32.dll stdcall';
function SinglePlainFile(Name: String): Boolean;
var H: THandle; I: TFileInfo;
begin
  Result := False;
  H := OpenGate(Name,0,7,0,3,$00200080,0);
  if H=THandle(-1) then exit;
  try Result := FileInfo(H,I) and (I.Links=1) and ((I.Attributes and $410)=0);
  finally Shut(H); end;
end;

function NoReparse(Name: String): Boolean;
var A: LongWord; E: Integer; Parent: String;
begin
  Result := False;
  if (Length(Name) < 3) or (Name[2] <> ':') then exit;
  A := Attr(Name); E := DLLGetLastError;
  if A = $FFFFFFFF then begin if (E <> 2) and (E <> 3) then exit; end
  else if (A and $400) <> 0 then exit;
  Parent := ExtractFileDir(Name);
  if (Length(Parent) >= 3) and (CompareText(Parent, Name) <> 0) then
    Result := NoReparse(Parent)
  else Result := True;
end;

function PlainTree(Dir: String; Depth: Integer): Boolean;
var R: TFindRec;
begin
  Result := False;
  if (Depth > 24) or (Seen > 6000) then exit;
  if FindFirst(AddBackslash(Dir)+'*', R) then begin
    try
      repeat
        if (R.Name <> '.') and (R.Name <> '..') then begin
          Seen := Seen + 1;
          if (Seen > 6000) or ((R.Attributes and $400) <> 0) then exit;
          if (R.Attributes and $10) <> 0 then begin
            if not PlainTree(AddBackslash(Dir)+R.Name,Depth+1) then exit;
          end else if not SinglePlainFile(AddBackslash(Dir)+R.Name) then exit;
        end;
      until not FindNext(R);
    finally FindClose(R); end;
  end else exit;
  Result := True;
end;

function SafePaths: Boolean;
var Root, Profile, Menu: String;
begin
  Root := ExpandConstant('{localappdata}\Programs\AuroraAI.Private');
  Profile := ExpandConstant('{localappdata}\AuroraAI.Private');
  Menu := ExpandConstant('{userprograms}\Aurora AI Private\Aurora AI.lnk');
  Result := (CompareText(Root, ExpandConstant('{app}')) = 0) and
    NoReparse(Root) and NoReparse(Profile+'\install.guard') and NoReparse(Profile+'\Profile') and NoReparse(Menu);
  if Result and DirExists(Root) then begin Seen := 0; Result := PlainTree(Root,0); end;
end;

function ExistingInstall: Boolean;
var Old: String; Id: AnsiString; N: Integer;
begin
  Result := RegQueryStringValue(HKCU64, 'Software\Microsoft\Windows\CurrentVersion\Uninstall\{AA87B3BB-0758-494B-B1D5-CC87E9837109}_is1', 'InstallLocation', Old) and
    (CompareText(RemoveBackslashUnlessRoot(Old),ExpandConstant('{app}'))=0) and
    FileSize(ExpandConstant('{app}\AURORA_INSTALLED_V1.id'),N) and (N=32) and
    LoadStringFromFile(ExpandConstant('{app}\AURORA_INSTALLED_V1.id'),Id) and
    (Id = 'AuroraAI-Private-Install-V1-ID!!');
end;

function LockGate(AllowCreate: Boolean): Boolean;
var Dir,Name: String; Mode,Hi: LongWord; I: TFileInfo;
begin
  Result := False;
  if (Gate <> 0) and (Gate <> THandle(-1)) then begin Result := True; exit; end;
  Dir := ExpandConstant('{localappdata}\AuroraAI.Private'); Name := Dir+'\install.guard';
  if not NoReparse(Name) then exit;
  if AllowCreate then begin
    if not ForceDirectories(Dir) then exit;
    Mode := 4; { OPEN_ALWAYS, never truncate }
  end else Mode := 3;
  Gate := OpenGate(Name,$80000000,0,0,Mode,$00200080,0); { read + exclusive sharing, open reparse point itself }
  if Gate=THandle(-1) then exit;
  Hi := 0;
  if (not FileInfo(Gate,I)) or (I.Links<>1) or ((I.Attributes and $410)<>0) or (SizeOfGate(Gate,Hi) <> 0) or (Hi <> 0) or not NoReparse(Name) then begin Shut(Gate); Gate := 0; exit; end;
  Result := True;
end;

function InitializeSetup: Boolean;
begin
  Result := not IsAdmin;
  if not Result then SuppressibleMsgBox('Run Aurora Setup as your ordinary Windows user, not as administrator.',mbError,MB_OK,IDOK);
end;

function PrepareToInstall(var NeedsRestart: Boolean): String;
var Existing: Boolean;
begin
  Result := 'Refused: unexpected path or unrelated existing installation. No profile migration.';
  if not SafePaths then exit;
  if FileExists(ExpandConstant('{userprograms}\Aurora AI Private\Aurora AI.lnk')) then
    if not SinglePlainFile(ExpandConstant('{userprograms}\Aurora AI Private\Aurora AI.lnk')) then exit;
  Existing := DirExists(ExpandConstant('{app}'));
  if Existing and not ExistingInstall then exit;
  if (not Existing) and (FileExists(ExpandConstant('{userprograms}\Aurora AI Private\Aurora AI.lnk')) or
      RegKeyExists(HKCU64,'Software\Microsoft\Windows\CurrentVersion\Uninstall\{AA87B3BB-0758-494B-B1D5-CC87E9837109}_is1')) then exit;
  Result := 'Close all installed Aurora windows and workers and retry. Setup will not stop them.';
  if LockGate(not Existing) then Result := '';
end;

function InitializeUninstall: Boolean;
begin
  Result := (not IsAdmin) and SafePaths and ExistingInstall and LockGate(False);
  if not Result then
    SuppressibleMsgBox('Close Aurora before removal, or check installation integrity. Your profile is preserved.',mbError,MB_OK,IDOK);
end;

procedure ReleaseGate;
begin
  if (Gate <> 0) and (Gate <> THandle(-1)) then begin Shut(Gate); Gate := 0; end;
end;
procedure DeinitializeSetup;
begin ReleaseGate; end;
procedure DeinitializeUninstall;
begin ReleaseGate; end;
