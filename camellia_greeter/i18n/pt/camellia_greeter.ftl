# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

wait-seconds = Tente novamente dentro de { $count ->
        [one] { $count } segundo
       *[other] { $count } segundos
    }.
wait-minutes = Tente novamente dentro de { $count ->
        [one] { $count } minuto
       *[other] { $count } minutos
    }.
power-failed = Não foi possível reiniciar ou encerrar o computador.
accounts-unavailable = As contas não estão disponíveis. Tente novamente daqui a pouco.
same-again = A mesma frase-passe outra vez
continue = Continuar
passphrases-differ = As frases-passe são diferentes.
passphrase-good = Uma boa frase-passe.
checking = A verificar...
setup-title = Damos-lhe as boas-vindas ao Camellia
setup-body = Crie a conta de administrador deste computador.
your-name = O seu nome
passphrase-new = Frase-passe (12 carateres ou mais)
recovery-key-title = A sua chave de recuperação
recovery-key-body = Se esquecer a frase-passe, esta chave é a única forma de voltar aos seus ficheiros. Escreva-a e guarde-a num local seguro. Só é mostrada uma vez.
recovery-key-saved = Já a guardei
log-in-manually = Iniciar sessão manualmente
choose-account = Escolha uma conta
passphrase = Frase-passe
other-account = Outra conta
forgot-passphrase = Esqueceu-se da frase-passe?
recover-body = Introduza a chave de recuperação e escolha uma nova frase-passe.
recovery-key = Chave de recuperação
new-passphrase = Nova frase-passe
back = Voltar
first-title = Olá, { $name }
first-body = Escolha a sua própria frase-passe. A que lhe deram deixa de funcionar e verá a sua chave de recuperação.
first-passphrase = A sua frase-passe (12 carateres ou mais)
locked = Este computador está bloqueado.
shut-down-question = Encerrar agora?
cancel = Cancelar
restart = Reiniciar
shut-down = Encerrar
