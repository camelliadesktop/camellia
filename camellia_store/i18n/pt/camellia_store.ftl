# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

store = Loja
disk-low = Disco quase cheio
disk-low-body = Restam { $left }. Remova aplicações ou ficheiros de que não precisa em Definições > Aplicações ou em Ficheiros.
disk-full = Disco cheio
disk-full-body = Restam apenas { $left }: não é possível instalar nem atualizar aplicações. Remova aplicações ou ficheiros de que não precisa em Definições > Aplicações ou em Ficheiros.
apps-open = Algumas aplicações não fecharam
apps-open-body = Guarde o seu trabalho e escolha “Reiniciar mesmo assim”. Tudo o que não estiver guardado perde-se.
restart-anyway = Reiniciar mesmo assim
restart-to-update = Reiniciar para atualizar
restart-to-update-body = Está pronta uma atualização do Camellia. Reinicie para concluir a instalação.
restart-now = Reiniciar agora
later = Mais tarde
app-updated = { $app } foi atualizada
app-updated-body = { $app } abre na nova versão da próxima vez.
apps-updated = { $count ->
        [one] { $count } aplicação foi atualizada
       *[other] { $count } aplicações foram atualizadas
    }
apps-updated-body = { $apps } e { $last }. Abrem na nova versão da próxima vez.
