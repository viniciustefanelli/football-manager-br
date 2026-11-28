#!/bin/bash
# Uso: make_app.sh <binario fm-play> <pasta de saida>
# Gera <saida>/FootballManagerBR.app (duplo clique abre o Terminal com o jogo).
set -e
BIN="$1"; OUT="$2"
APP="$OUT/FootballManagerBR.app"
rm -rf "$APP"; mkdir -p "$APP/Contents/MacOS"
cp "$BIN" "$APP/Contents/MacOS/fm-play"
cat > "$APP/Contents/MacOS/FootballManagerBR" <<'LAUNCH'
#!/bin/bash
DIR="$(cd "$(dirname "$0")" && pwd)"
xattr -dr com.apple.quarantine "$DIR/../.." 2>/dev/null
chmod +x "$DIR/fm-play" 2>/dev/null
osascript - "$DIR/fm-play" <<'OSA'
on run argv
  tell application "Terminal"
    activate
    do script (quoted form of item 1 of argv) & "; echo; echo 'O jogo terminou (se algo deu errado, copie o texto acima e me mande). Pode fechar esta janela.'"
  end tell
end run
OSA
LAUNCH
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Football Manager BR</string>
<key>CFBundleDisplayName</key><string>Football Manager BR</string>
<key>CFBundleIdentifier</key><string>br.football-manager.jogo</string>
<key>CFBundleExecutable</key><string>FootballManagerBR</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>0.4</string>
<key>CFBundleShortVersionString</key><string>0.4</string>
<key>LSMinimumSystemVersion</key><string>11.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
chmod +x "$APP/Contents/MacOS/FootballManagerBR" "$APP/Contents/MacOS/fm-play"
