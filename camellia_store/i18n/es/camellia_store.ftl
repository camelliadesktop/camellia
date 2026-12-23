# Copyright 2026 The Camellia Contributors. All rights reserved.
# Use of this source code is governed by a BSD-style license that can be
# found in the LICENSE file.

store = Tienda
disk-low = Disco casi lleno
disk-low-body = Quedan { $left }. Elimina aplicaciones o archivos que no necesites en Configuración > Aplicaciones o en Archivos.
disk-full = Disco lleno
disk-full-body = Solo quedan { $left }: no se pueden instalar ni actualizar aplicaciones. Elimina aplicaciones o archivos que no necesites en Configuración > Aplicaciones o en Archivos.
apps-open = Algunas aplicaciones no se han cerrado
apps-open-body = Guarda tu trabajo en ellas y elige «Reiniciar de todos modos». Se perderá todo lo que no esté guardado.
restart-anyway = Reiniciar de todos modos
restart-to-update = Reinicia para actualizar
restart-to-update-body = Hay una actualización de Camellia lista. Reinicia para terminar de instalarla.
restart-now = Reiniciar ahora
later = Más tarde
app-updated = { $app } se ha actualizado
app-updated-body = { $app } se abrirá en su nueva versión la próxima vez.
apps-updated = { $count ->
        [one] Se ha actualizado { $count } aplicación
       *[other] Se han actualizado { $count } aplicaciones
    }
apps-updated-body = { $apps } y { $last }. Se abrirán en su nueva versión la próxima vez.
