object ManagedMods {
    val files = mapOf(
        "collective.jar" to "collective",
        "baritone.jar" to "baritone",
        "fabric-api.jar" to "fabric-api"
    )
    val ids = files.values.toSet() + "fabric-language-kotlin"
}
