package com.example.knot.statics.web;

import static com.example.knot.statics.ApiPaths.BASE;

@RestController
@RequestMapping(BASE + "/orders")
public class OrderController {
    @GetMapping("/{id}")
    public String read(@PathVariable long id) {
        return "";
    }
}
