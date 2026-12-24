package memoweave.syncwire

import java.time.OffsetDateTime
import java.util.UUID
import kotlinx.serialization.json.*

/**
 * Contract-specific interpreter for the JSON Schema Draft-07 subset emitted by schemars.
 * Supports both scalar `"type": "string"` and union `"type": ["string", "null"]` fields
 * emitted for Rust `Option<T>` primitives (`mobile-chat-v1`, `mobile-kb-v1`, `profile_id`).
 */
class WireSchemaValidator(private val root: JsonObject) {
    fun errors(value: JsonElement, s: JsonObject = root, path: String = "$"): List<String> {
        s["\$ref"]?.jsonPrimitive?.content?.let { reference ->
            return errors(value, root["definitions"]!!.jsonObject[reference.substringAfterLast('/')]!!.jsonObject, path)
        }
        val result = mutableListOf<String>()
        fun fail(message: String) { result.add("$path: $message") }
        s["anyOf"]?.jsonArray?.let { variants ->
            if (variants.none { errors(value, it.jsonObject, path).isEmpty() }) fail("anyOf mismatch")
        }
        s["oneOf"]?.jsonArray?.let { variants ->
            if (variants.count { errors(value, it.jsonObject, path).isEmpty() } != 1) fail("oneOf mismatch")
        }
        s["not"]?.let { if (errors(value, it.jsonObject, path).isEmpty()) fail("forbidden value") }
        s["const"]?.let { if (value != it) fail("const mismatch") }
        s["enum"]?.jsonArray?.let { if (value !in it) fail("enum mismatch") }
        val allowedTypes: List<String>? = when (val typeEl = s["type"]) {
            null -> null
            is JsonPrimitive -> listOf(typeEl.content)
            is JsonArray -> typeEl.map { it.jsonPrimitive.content }
            else -> error("Unsupported generated schema type: $typeEl")
        }
        val primitive = value as? JsonPrimitive
        val number = if (primitive?.isString == false) primitive.doubleOrNull else null
        fun matchesType(type: String): Boolean = when (type) {
            "null" -> value is JsonNull
            "object" -> value is JsonObject
            "array" -> value is JsonArray
            "string" -> primitive?.isString == true
            "boolean" -> primitive?.isString == false && primitive.booleanOrNull != null
            "integer" -> number != null && number.isFinite() && number == kotlin.math.floor(number)
            "number" -> number != null && number.isFinite()
            else -> error("Unsupported generated schema type: $type")
        }
        val correctType = allowedTypes == null || allowedTypes.any { matchesType(it) }
        if (!correctType) return result + "$path: expected ${allowedTypes.joinToString("|")}"
        if (value is JsonArray) {
            s["minItems"]?.jsonPrimitive?.int?.let { if (value.size < it) fail("too few items") }
            s["maxItems"]?.jsonPrimitive?.int?.let { if (value.size > it) fail("too many items") }
            s["items"]?.jsonObject?.let { item -> value.forEachIndexed { i, v -> result += errors(v, item, "$path[$i]") } }
        }
        if (value is JsonObject) {
            if (s["additionalProperties"] == JsonPrimitive(false)) {
                val known = s["properties"]?.jsonObject?.keys ?: emptySet()
                if (value.keys.any { it !in known }) fail("unknown property")
            }
            s["required"]?.jsonArray?.forEach { if (it.jsonPrimitive.content !in value) fail("missing ${it.jsonPrimitive.content}") }
            s["properties"]?.jsonObject?.forEach { (name, schema) ->
                value[name]?.let { result += errors(it, schema.jsonObject, "$path.$name") }
            }
        }
        if (number != null) {
            s["minimum"]?.jsonPrimitive?.double?.let { if (number < it) fail("below minimum") }
            s["maximum"]?.jsonPrimitive?.double?.let { if (number > it) fail("above maximum") }
        }
        if (primitive?.isString == true) {
            val text = primitive.content
            s["minLength"]?.jsonPrimitive?.int?.let { if (text.codePointCount(0, text.length) < it) fail("too short") }
            s["maxLength"]?.jsonPrimitive?.int?.let { if (text.codePointCount(0, text.length) > it) fail("too long") }
            s["pattern"]?.jsonPrimitive?.content?.let { if (!Regex(it).containsMatchIn(text)) fail("pattern mismatch") }
            when (s["format"]?.jsonPrimitive?.content) {
                "uuid" -> try {
                    require(Regex("[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}").matches(text))
                    UUID.fromString(text)
                } catch (_: IllegalArgumentException) { fail("invalid uuid") }
                "date-time" -> try { OffsetDateTime.parse(text) } catch (_: Exception) { fail("invalid date-time") }
            }
        }
        return result
    }
}
