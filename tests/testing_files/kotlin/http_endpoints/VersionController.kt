package com.example.khttp

@RestController
@RequestMapping("/meta")
class VersionController {

    @GetMapping("/$META_VERSION/info")
    fun info(): String = ""

    @GetMapping("/legacy/" + LEGACY_PREFIX)
    fun legacy(): String = ""
}
