#!/bin/bash
# Atalho de duplo clique: abre o jogo no Terminal e mostra diagnostico se algo falhar.
cd "$(dirname "$0")" || { echo "Nao consegui entrar na pasta do jogo."; read -r -p "Enter..." _; exit 1; }
echo "Football Manager BR: iniciando..."
echo "Pasta: $(pwd)"
echo "Mac: $(uname -m)  macOS $(sw_vers -productVersion 2>/dev/null)"
xattr -dr com.apple.quarantine . 2>/dev/null
chmod +x ./fm-play 2>/dev/null
if [ ! -f ./fm-play ]; then
  echo "ERRO: o arquivo fm-play nao esta nesta pasta. Descompacte o zip inteiro e abra de dentro da pasta."
else
  ./fm-play
  code=$?
  echo
  echo "O jogo terminou (codigo $code)."
  if [ "$code" -ne 0 ]; then
    echo "Se apareceu 'Killed' ou 'Bad CPU type' ou 'permission denied' acima, me mande esse texto."
  fi
fi
echo
read -r -p "Pressione Enter para fechar..." _
