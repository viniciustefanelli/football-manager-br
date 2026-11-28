#!/bin/bash
# Atalho de duplo clique: abre o jogo no Terminal.
cd "$(dirname "$0")" || exit 1
xattr -dr com.apple.quarantine . 2>/dev/null
chmod +x ./fm-play
./fm-play
echo
read -r -p "Pressione Enter para fechar..." _
