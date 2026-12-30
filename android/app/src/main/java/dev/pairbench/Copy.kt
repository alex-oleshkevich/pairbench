package dev.pairbench

import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.serialization.json.decodeFromJsonElement
import kotlinx.serialization.json.int
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long

class Entry(item: Item) {
    val id = item.id
    val kind = item.kind
    var item by mutableStateOf(item)
    val parent = item.parent
    val agent by derivedStateOf { this.item.kind == "tool" && this.item.tool == "agent" }
    /** Read instead of the item, so that a word more does not arrange the whole conversation anew. */
    val page by derivedStateOf { shownPage(this.item) != null }
    val handed: Pair<Boolean, String>? by derivedStateOf { handed(this.item) }
}

class Copy {
    var head by mutableStateOf<Head?>(null)
    val entries = mutableStateListOf<Entry>()
    var place = Place()

    /** False if something before this step is missing. */
    fun apply(step: Step): Boolean {
        val known = step.epoch == place.epoch
        if (known && step.to <= place.number) return true
        if (!step.update.all && !(known && step.from <= place.number)) return false
        step.update.head?.let { head = it }
        val next = if (step.update.all) mutableListOf<Entry>() else null
        for ((at, change) in step.update.items) {
            val index = at.jsonPrimitive.int
            val list: MutableList<Entry> = next ?: entries
            val entry = list.getOrNull(index)
            val whole = change.jsonObject["whole"]
            if (whole != null) {
                val item = JSON.decodeFromJsonElement<Item>(whole)
                if (entry == null) list.add(Entry(item))
                else if (entry.id == item.id && entry.kind == item.kind) entry.item = item
                else list[index] = Entry(item)
            } else if (entry != null) {
                val more = change.jsonObject.getValue("more").jsonObject
                val text = more.getValue("text").jsonPrimitive.content
                val updated = more.getValue("updated").jsonPrimitive.long
                val old = entry.item
                entry.item = if (old.kind == "tool") old.copy(output = (old.output ?: "") + text, updated = updated)
                else old.copy(text = old.text + text, updated = updated)
            }
        }
        if (next != null) {
            entries.clear()
            entries.addAll(next)
        }
        place = Place(step.epoch, step.to)
        return true
    }
}
