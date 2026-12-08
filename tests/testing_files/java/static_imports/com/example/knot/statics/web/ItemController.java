package com.example.knot.statics.web;

import static com.example.knot.statics.ApiPaths.*;

@RestController
@RequestMapping(ITEMS)
public class ItemController {
    @GetMapping
    public String list() {
        return "";
    }
}
